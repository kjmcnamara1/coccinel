/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The rows of the context menu of a page, as UI/Qt/ContextMenus.cpp builds them, without the items of the
//! developer tools, extensions, dictionary lookup and the search engine.

use libipc_rust::wire::Utf16String;

use crate::hub::interaction::{
    ContextMenuKind, ContextMenuRequest, MediaAction, NavigationAction, NavigationTarget, url_text,
};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum MenuAction {
    Navigate(NavigationTarget, NavigationAction),
    Media(MediaAction),
    CopyText(String),
    CopyImage,
    CutSelection,
    CopySelection,
    Paste { is_plain_text_only: bool },
    SelectAll,
    ReplaceMisspelling(Utf16String),
    IgnoreMisspelling(Utf16String),
    LearnMisspelling(Utf16String),
    Back,
    Forward,
    Reload,
    Inspect,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Row {
    Separator,
    /// An item without an action is disabled.
    Item {
        label: String,
        shortcut: Option<&'static str>,
        action: Option<MenuAction>,
    },
}

impl Row {
    pub(super) fn is_enabled(&self) -> bool {
        matches!(self, Self::Item { action: Some(_), .. })
    }
}

/// What the menu needs to know about the view besides the request.
pub(super) struct ViewInfo {
    pub can_navigate_back: bool,
    pub can_navigate_forward: bool,
}

struct Menu(Vec<Row>);

impl Menu {
    fn item(&mut self, label: impl Into<String>, action: MenuAction) {
        self.0.push(Row::Item {
            label: label.into(),
            shortcut: None,
            action: Some(action),
        });
    }

    fn item_if(&mut self, label: &str, shortcut: Option<&'static str>, action: Option<MenuAction>) {
        self.0.push(Row::Item {
            label: label.to_owned(),
            shortcut,
            action,
        });
    }

    fn separator(&mut self) {
        self.0.push(Row::Separator);
    }

    fn navigate(&mut self, label: &str, target: NavigationTarget, action: NavigationAction) {
        self.item(label, MenuAction::Navigate(target, action));
    }

    fn link_actions(&mut self, url: &str) {
        let (copy_label, copied) = if let Some(address) = url.strip_prefix("mailto:") {
            ("Copy Email Address", address)
        } else if let Some(number) = url.strip_prefix("tel:") {
            ("Copy Phone Number", number)
        } else {
            ("Copy Link", url)
        };
        use NavigationAction::*;
        self.navigate("Open Link in New Tab", NavigationTarget::Link, OpenInNewTab);
        self.navigate("Open Link in New Window", NavigationTarget::Link, OpenInNewWindow);
        self.navigate(
            "Open Link in Private Window",
            NavigationTarget::Link,
            OpenInPrivateWindow,
        );
        self.separator();
        self.item(copy_label, MenuAction::CopyText(copied.to_owned()));
        self.navigate("Download Linked File", NavigationTarget::Link, Download);
        self.navigate("Save Link As…", NavigationTarget::Link, SaveAs);
    }

    fn text_edit_actions(&mut self, is_editable: bool, has_selected_text: bool) {
        if is_editable {
            self.item_if("Cut", Some("Ctrl+X"), Some(MenuAction::CutSelection));
        }
        if is_editable || has_selected_text {
            self.item_if("Copy", Some("Ctrl+C"), Some(MenuAction::CopySelection));
        }
        if is_editable {
            self.item_if(
                "Paste",
                Some("Ctrl+V"),
                Some(MenuAction::Paste {
                    is_plain_text_only: false,
                }),
            );
            self.item_if(
                "Paste and Match Style",
                Some("Ctrl+Shift+V"),
                Some(MenuAction::Paste {
                    is_plain_text_only: true,
                }),
            );
            self.item_if("Select All", Some("Ctrl+A"), Some(MenuAction::SelectAll));
        }
    }

    fn spelling_actions(&mut self, request: &ContextMenuRequest) {
        let Some(word) = &request.misspelled_word else {
            return;
        };
        for guess in &request.spelling_guesses {
            self.item(guess.to_string_lossy(), MenuAction::ReplaceMisspelling(guess.clone()));
        }
        if request.spelling_guesses.is_empty() {
            self.item_if("No Guesses Found", None, None);
        }
        self.separator();
        self.item("Ignore Spelling", MenuAction::IgnoreMisspelling(word.clone()));
        self.item("Learn Spelling", MenuAction::LearnMisspelling(word.clone()));
    }

    fn inspect_action(&mut self, request: &ContextMenuRequest) {
        if request.can_inspect_element {
            self.separator();
            self.item("Inspect Element", MenuAction::Inspect);
        }
    }

    fn page(&mut self, request: &ContextMenuRequest, view: &ViewInfo) {
        let is_about_page = !request.is_editable && request.selected_text.is_none();
        self.spelling_actions(request);
        self.separator();
        if is_about_page {
            self.item_if(
                "Back",
                Some("Alt+Left"),
                view.can_navigate_back.then_some(MenuAction::Back),
            );
            self.item_if(
                "Forward",
                Some("Alt+Right"),
                view.can_navigate_forward.then_some(MenuAction::Forward),
            );
            self.item_if("Reload", Some("Ctrl+R"), Some(MenuAction::Reload));
        }
        self.separator();
        self.text_edit_actions(request.is_editable, request.selected_text.is_some());
        self.inspect_action(request);
    }

    fn image(&mut self, request: &ContextMenuRequest, url: &str) {
        use NavigationAction::*;
        if let Some(link) = &request.link_url {
            self.link_actions(&url_text(link));
            self.separator();
        }
        self.navigate("Open Image in New Tab", NavigationTarget::Resource, OpenInNewTab);
        self.navigate("Open Image", NavigationTarget::Resource, Open);
        self.separator();
        self.item_if(
            "Copy Image",
            None,
            request.image_can_be_copied.then_some(MenuAction::CopyImage),
        );
        self.item("Copy Image Address", MenuAction::CopyText(url.to_owned()));
        self.navigate("Save Image As…", NavigationTarget::Resource, SaveAs);
        self.inspect_action(request);
    }

    fn media(&mut self, request: &ContextMenuRequest) {
        let Some(media) = &request.media else {
            return;
        };
        let mut toggle = |label: &str, action| self.item(label, MenuAction::Media(action));
        toggle(if media.is_playing { "Pause" } else { "Play" }, MediaAction::TogglePlay);
        toggle(if media.is_muted { "Unmute" } else { "Mute" }, MediaAction::ToggleMute);
        toggle(
            if media.has_user_agent_controls {
                "Hide Controls"
            } else {
                "Show Controls"
            },
            MediaAction::ToggleControls,
        );
        toggle(
            if media.is_looping { "Loop ✓" } else { "Loop" },
            MediaAction::ToggleLoop,
        );
        self.separator();
        if media.is_picture_in_picture {
            self.item(
                "Exit Picture in Picture",
                MenuAction::Media(MediaAction::TogglePictureInPicture),
            );
        } else if media.can_enter_picture_in_picture {
            self.item(
                "Picture in Picture",
                MenuAction::Media(MediaAction::TogglePictureInPicture),
            );
        }
        if media.is_video {
            let label = if media.is_fullscreen {
                "Exit Full Screen"
            } else {
                "Full Screen"
            };
            self.item(label, MenuAction::Media(MediaAction::ToggleFullscreen));
        }
        self.separator();
        if let Some(url) = &media.media_url {
            // The page controls the media URL, so it is opened only as a navigation from the page.
            if request.resource_url.is_some() {
                let (in_new_tab, here) = if media.is_video {
                    ("Open Video in New Tab", "Open Video")
                } else {
                    ("Open Audio in New Tab", "Open Audio")
                };
                self.navigate(in_new_tab, NavigationTarget::Resource, NavigationAction::OpenInNewTab);
                self.navigate(here, NavigationTarget::Resource, NavigationAction::Open);
            }
            let label = if media.is_video {
                "Copy Video Address"
            } else {
                "Copy Audio Address"
            };
            self.item(label, MenuAction::CopyText(url_text(url)));
        }
        self.inspect_action(request);
    }

    /// Leaves out the separators at the ends and the ones that follow another, as a QMenu does.
    fn finish(self) -> Vec<Row> {
        let mut rows: Vec<Row> = Vec::new();
        for row in self.0 {
            if row == Row::Separator && rows.last().is_none_or(|last| *last == Row::Separator) {
                continue;
            }
            rows.push(row);
        }
        if rows.last() == Some(&Row::Separator) {
            rows.pop();
        }
        rows
    }
}

// shortcut: a selected URL gets the page menu instead of one that opens it, and selected text gets no search item;
// add them once the GPUI UI opens tabs and knows the search engine.
pub(super) fn rows(request: &ContextMenuRequest, view: &ViewInfo) -> Vec<Row> {
    let mut menu = Menu(Vec::new());
    match request.kind {
        ContextMenuKind::Link if request.link_url.is_some() => {
            menu.link_actions(&url_text(request.link_url.as_ref().unwrap()));
            menu.inspect_action(request);
        }
        ContextMenuKind::Image if request.resource_url.is_some() => {
            menu.image(request, &url_text(request.resource_url.as_ref().unwrap()));
        }
        ContextMenuKind::Media if request.media.is_some() => menu.media(request),
        _ => menu.page(request, view),
    }
    menu.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(rows: &[Row]) -> Vec<&str> {
        rows.iter()
            .map(|row| match row {
                Row::Separator => "-",
                Row::Item { label, .. } => label.as_str(),
            })
            .collect()
    }

    #[test]
    fn separators_collapse() {
        let menu = Menu(vec![
            Row::Separator,
            Row::Separator,
            Row::Item {
                label: "A".into(),
                shortcut: None,
                action: None,
            },
        ]);
        let mut menu = Menu(menu.finish());
        menu.separator();
        menu.separator();
        menu.item("B", MenuAction::Back);
        menu.separator();
        assert_eq!(labels(&menu.finish()), ["A", "-", "B"]);
    }

    #[test]
    fn link_copies_the_address_of_an_email_link() {
        let mut menu = Menu(Vec::new());
        menu.link_actions("mailto:someone@example.com");
        let rows = menu.finish();
        assert_eq!(
            labels(&rows)[..4],
            [
                "Open Link in New Tab",
                "Open Link in New Window",
                "Open Link in Private Window",
                "-"
            ]
        );
        assert!(rows.contains(&Row::Item {
            label: "Copy Email Address".into(),
            shortcut: None,
            action: Some(MenuAction::CopyText("someone@example.com".into())),
        }));
    }

    #[test]
    fn editable_page_has_text_edit_items_only() {
        let mut menu = Menu(Vec::new());
        menu.text_edit_actions(true, false);
        assert_eq!(
            labels(&menu.finish()),
            ["Cut", "Copy", "Paste", "Paste and Match Style", "Select All"]
        );
        let mut menu = Menu(Vec::new());
        menu.text_edit_actions(false, true);
        assert_eq!(labels(&menu.finish()), ["Copy"]);
    }
}
