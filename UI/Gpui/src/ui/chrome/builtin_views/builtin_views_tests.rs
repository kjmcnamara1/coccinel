/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

use std::collections::BTreeMap;

use super::*;

fn setting(name: &str, value: &str, control: SettingControl) -> SettingEntry {
    SettingEntry {
        group: name.split('.').next().unwrap().to_owned(),
        name: name.to_owned(),
        value: value.to_owned(),
        default_value: "x".to_owned(),
        description: "What it does.".to_owned(),
        is_modified: false,
        has_effect: true,
        control,
    }
}

fn settings_page(settings: Vec<SettingEntry>) -> String {
    let data = PageData {
        settings,
        ..PageData::default()
    };
    render_page(BuiltinView::Settings, &data, None, &ResolvedTheme::default(), "tok")
}

#[test]
fn every_page_has_its_address_and_title() {
    for view in BuiltinView::ALL {
        assert_eq!(BuiltinView::for_url(&view.url()), Some((view, None)));
        let dir = Path::new("/d/pages");
        assert_eq!(BuiltinView::for_file_url(&file_url(&view.file(dir)), dir), Some(view));
    }
}

#[test]
fn addresses_open_pages_with_their_filter() {
    assert_eq!(
        BuiltinView::for_url(" About:History/ "),
        Some((BuiltinView::History, None))
    );
    assert_eq!(
        BuiltinView::for_url("about:help?q=tab%20close"),
        Some((BuiltinView::Help, Some("tab close".to_owned())))
    );
    assert_eq!(
        BuiltinView::for_url("about:keymaps?q=normal#top"),
        Some((BuiltinView::KeyMap, Some("normal#top".to_owned())))
    );
    assert_eq!(BuiltinView::for_url("about:licenses"), Some((BuiltinView::About, None)));
    for url in [
        "about:blank",
        "about:settings-old",
        "https://a.test/about:settings",
        "about:",
        "",
    ] {
        assert_eq!(BuiltinView::for_url(url), None, "{url}");
    }
}

#[test]
fn settings_get_the_control_their_type_needs() {
    let html = settings_page(vec![
        setting("a.flag", "true", SettingControl::Switch),
        setting(
            "a.size",
            "3",
            SettingControl::Number {
                is_float: false,
                min: Some(0),
                max: None,
            },
        ),
        setting("b.name", "x", SettingControl::Text),
        setting("b.few", "one", SettingControl::Choice(vec!["one".into(), "two".into()])),
        setting(
            "b.many",
            "c",
            SettingControl::Choice(["a", "b", "c", "d", "e"].map(String::from).to_vec()),
        ),
        setting("c.list", "x\ny", SettingControl::List),
    ]);
    assert!(html.contains("role=\"switch\" aria-label=\"a.flag\" aria-checked=\"true\""));
    assert!(html.contains("type=\"number\" step=\"1\" min=\"0\" value=\"3\""));
    assert!(html.contains("<input type=\"radio\" name=\"b.few\" value=\"one\" checked>"));
    assert!(html.contains("<option value=\"c\" selected>c</option>"));
    assert!(html.contains("<textarea rows=\"2\" spellcheck=\"false\" aria-label=\"c.list\">x\ny</textarea>"));
    // A heading and a table of contents entry for each group.
    assert_eq!(html.matches("<h2>").count(), 3);
    assert!(html.contains("<h3>On this page</h3>"));
    // The other pages are tabs across the top, with this one chosen.
    assert!(html.contains("<a href=\"about:settings\" role=\"tab\" class=\"current\" aria-selected=\"true\">Settings</a>"));
    assert!(html.contains("<a href=\"about:history\" role=\"tab\">History</a>"));
    assert!(html.contains("nav a.active{"));
    assert!(html.contains("const updateActiveSection ="));
    assert!(html.contains("const TOKEN = \"tok\""));
}

#[test]
fn page_text_is_escaped() {
    let html = settings_page(vec![setting("a.<b>", "\"</textarea><script>", SettingControl::List)]);
    assert!(!html.contains("</textarea><script>"));
    assert!(html.contains("&quot;&lt;/textarea&gt;&lt;script&gt;"));
    assert!(!html.contains("a.<b>"));
}

#[test]
fn control_text_puts_one_item_a_line() {
    assert_eq!(
        control_text(&SettingValue::StringList(vec!["a".into(), "b".into()])),
        "a\nb"
    );
    let map = BTreeMap::from([("g".to_owned(), "https://g.test/?q={}".to_owned())]);
    assert_eq!(control_text(&SettingValue::StringMap(map)), "g = https://g.test/?q={}");
    assert_eq!(control_text(&SettingValue::Bool(true)), "true");
}

#[test]
fn empty_pages_say_so() {
    let html = render_page(
        BuiltinView::History,
        &PageData::default(),
        None,
        &ResolvedTheme::default(),
        "t",
    );
    assert!(html.contains("No history."));
    assert!(html.contains("<title>History</title>"));
}

#[test]
fn color_settings_show_theme_swatch_picker_and_placeholder() {
    let html = settings_page(vec![
        setting(
            "colors.tabs.bar.bg",
            "",
            SettingControl::Color {
                theme_color: "#28201b".to_owned(),
            },
        ),
        setting(
            "colors.hints.bg",
            "#ff5500",
            SettingControl::Color {
                theme_color: "#d9a05bf2".to_owned(),
            },
        ),
    ]);
    assert!(html.contains("data-color-picker data-theme-color=\"#28201b\""));
    assert!(html.contains("<span class=\"swatch-fill\" style=\"background:#28201b\"></span>"));
    assert!(html.contains("value=\"\" placeholder=\"theme: #28201b\""));
    assert!(html.contains("<span class=\"swatch-fill\" style=\"background:#ff5500\"></span>"));
    assert!(html.contains("value=\"#ff5500\" placeholder=\"theme: #d9a05bf2\""));
    assert!(html.contains("const openPicker ="));
}

#[test]
fn theme_colors_become_css_properties() {
    let css = theme_css(&ResolvedTheme::default());
    assert!(css.starts_with("--bg:#1e1815;"));
    assert!(css.ends_with("color-scheme:dark"));
}

#[test]
fn keymaps_page_renders_add_form_and_remove_buttons() {
    let data = PageData {
        keybindings: vec![KeyBindingEntry {
            mode: Mode::Normal,
            keys: "gJ".to_owned(),
            command: "tab-move +".to_owned(),
            desc: Some("Move tab forward".to_owned()),
        }],
        ..PageData::default()
    };
    let html = render_page(BuiltinView::KeyMap, &data, None, &ResolvedTheme::default(), "t");
    assert!(html.contains("id=\"keymap-add\""));
    assert!(html.contains("data-field=\"mode\""));
    assert!(html.contains("data-field=\"keys\""));
    assert!(html.contains("data-field=\"command\""));
    assert!(html.contains("data-op=\"unbind\" data-mode=\"normal\" data-keys=\"gJ\""));
    assert!(html.contains("op: \"bind\""));
}

#[test]
fn settings_page_embeds_cog_favicon_link() {
    let html = settings_page(Vec::new());
    assert!(html.contains("<link rel=\"icon\" type=\"image/svg+xml\" href=\"data:image/svg+xml,"));
    assert!(html.contains("circle cx='12' cy='12' r='3'"));
}

#[test]
fn settings_page_renders_section_icons_in_toc_and_headings() {
    let html = settings_page(vec![
        setting("tabs.autoshow", "true", SettingControl::Switch),
        setting("colors.tabs.bar.bg", "", SettingControl::Color { theme_color: "#28201b".to_owned() }),
    ]);
    assert!(html.contains("<svg viewBox=\"0 0 24 24\""));
    assert!(html.contains("aria-hidden=\"true\""));
}

#[test]
fn only_page_files_are_pages() {
    let dir = Path::new("/home/a b/pages");
    assert_eq!(
        file_url(&BuiltinView::Help.file(dir)),
        "file:///home/a%20b/pages/help.html"
    );
    assert_eq!(
        BuiltinView::for_file_url("file:///home/a%20b/pages/help.html?x", dir),
        Some(BuiltinView::Help)
    );
    assert_eq!(BuiltinView::for_file_url("file:///home/a/other/help.html", dir), None);
    assert_eq!(BuiltinView::for_file_url("https://x.test/pages/help.html", dir), None);
}
