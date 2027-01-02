/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Tests of the Shell integration logic that runs without a window.

use std::fs;
use std::path::PathBuf;

use super::*;

fn temp_basedir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fret-fret-shell-{label}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("config")).unwrap();
    dir
}

fn default_config() -> Config {
    let base = std::env::temp_dir().join("fret-fret-shell-never-written");
    let mut config = Config::new(ConfigPaths::from_dirs(base.join("config"), base.join("data")));
    config
        .set_from_str(
            "url.searchengines",
            "g='https://www.google.com/search?q={}', gh='https://github.com/search?q={}', \
             w='https://en.wikipedia.org/wiki/Special:Search?search={}'",
            None,
        )
        .unwrap();
    config
}

fn config_with(settings: &[(&str, &str)]) -> Config {
    let mut config = default_config();
    for (name, value) in settings {
        config.set_from_str(name, value, None).unwrap();
    }
    config
}

fn segments(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

// Command line

#[test]
fn split_command_sigil_defaults_to_colon_for_other_text() {
    assert_eq!(split_command_sigil(""), (":", ""));
    assert_eq!(split_command_sigil("éa"), (":", "éa"));
    assert_eq!(split_command_sigil("::open"), (":", ":open"));
    assert_eq!(split_command_sigil("?back ward"), ("?", "back ward"));
}

// :open resolution

#[test]
fn resolve_open_url_empty_input_opens_the_default_page() {
    assert_eq!(resolve_open_url(&default_config(), ""), "about:blank");
    assert_eq!(resolve_open_url(&default_config(), "   "), "about:blank");
    let config = config_with(&[("url.default_page", "https://start.example/")]);
    assert_eq!(resolve_open_url(&config, ""), "https://start.example/");
    let config = config_with(&[("url.default_page", "")]);
    assert_eq!(resolve_open_url(&config, ""), "about:blank");
}

#[test]
fn resolve_open_url_uses_the_named_search_engine() {
    let config = default_config();
    assert_eq!(
        resolve_open_url(&config, "g rust lang"),
        "https://www.google.com/search?q=rust+lang"
    );
    assert_eq!(
        resolve_open_url(&config, "  w   C++ & co  "),
        "https://en.wikipedia.org/wiki/Special:Search?search=C%2B%2B+%26+co"
    );
    // A first word that names no engine makes the whole text a DEFAULT search.
    assert_eq!(resolve_open_url(&config, "zz foo"), "https://duckduckgo.com/?q=zz+foo");
}

#[test]
fn resolve_open_url_recognizes_addresses() {
    let config = default_config();
    assert_eq!(resolve_open_url(&config, "example.com"), "https://example.com");
    assert_eq!(
        resolve_open_url(&config, "example.com/a?b#c"),
        "https://example.com/a?b#c"
    );
    assert_eq!(resolve_open_url(&config, "http://example.com"), "http://example.com");
    assert_eq!(resolve_open_url(&config, "file:///tmp/a.pdf"), "file:///tmp/a.pdf");
    assert_eq!(resolve_open_url(&config, "about:blank"), "about:blank");
    assert_eq!(
        resolve_open_url(&config, "192.168.0.1:8080"),
        "https://192.168.0.1:8080"
    );
    let localhost = resolve_open_url(&config, "localhost:8080");
    assert!(localhost.ends_with("://localhost:8080"), "{localhost}");
    // A bare word is a search, not a host.
    assert_eq!(resolve_open_url(&config, "rust"), "https://duckduckgo.com/?q=rust");
}

#[test]
fn resolve_open_url_auto_search_never_opens_text_as_an_address() {
    let config = config_with(&[("url.auto_search", "never")]);
    assert_eq!(resolve_open_url(&config, "rust"), "https://rust");
    // Search engine keywords still work.
    assert_eq!(
        resolve_open_url(&config, "g rust"),
        "https://www.google.com/search?q=rust"
    );
}

#[test]
fn resolve_open_url_auto_search_schemeless_searches_text_without_a_scheme() {
    let config = config_with(&[("url.auto_search", "schemeless")]);
    assert_eq!(
        resolve_open_url(&config, "example.com"),
        "https://duckduckgo.com/?q=example.com"
    );
    assert_eq!(resolve_open_url(&config, "https://example.com"), "https://example.com");
    assert_eq!(resolve_open_url(&config, "about:blank"), "about:blank");
}

#[test]
fn resolve_open_url_opens_blank_url_for_bare_keyword() {
    let dir = temp_basedir("blank-url");
    fs::write(
        dir.join("config/searchengines"),
        "g: https://www.google.com/search?q=$s blank=https://www.google.com/ Google\n\
         gh: https://github.com/search?q=$s GitHub\n",
    )
    .unwrap();
    let mut config = Config::new(ConfigPaths::from_dirs(dir.join("config"), dir.join("data")));
    config.reload().unwrap();
    assert_eq!(resolve_open_url(&config, "g"), "https://www.google.com/");
    assert_eq!(
        resolve_open_url(&config, "g rust"),
        "https://www.google.com/search?q=rust"
    );
    assert_eq!(resolve_open_url(&config, "gh"), "https://duckduckgo.com/?q=gh");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn searchengines_file_rules_join_and_override_the_setting() {
    let dir = temp_basedir("searchengines");
    fs::write(
        dir.join("config/searchengines"),
        "g|gg|Google: https://g.example/?q=%s\nw|Wiki: https://w.example/$s{_} blank=https://w.example/\n",
    )
    .unwrap();
    let mut config = Config::new(ConfigPaths::from_dirs(dir.join("config"), dir.join("data")));
    config.reload().unwrap();
    assert_eq!(resolve_open_url(&config, "gg a b"), "https://g.example/?q=a+b");
    assert_eq!(resolve_open_url(&config, "g a"), "https://g.example/?q=a");
    assert_eq!(resolve_open_url(&config, "w a b"), "https://w.example/a_b");
    let _ = fs::remove_dir_all(dir);
}

// :navigate

#[test]
fn navigate_up_drops_path_segments_query_and_anchor() {
    let url = "https://example.com/a/b/c?x=1#y";
    assert_eq!(navigate_up_url(url, 1).as_deref(), Some("https://example.com/a/b/"));
    assert_eq!(navigate_up_url(url, 0).as_deref(), Some("https://example.com/a/b/"));
    assert_eq!(navigate_up_url(url, 2).as_deref(), Some("https://example.com/a/"));
    assert_eq!(navigate_up_url(url, 99).as_deref(), Some("https://example.com/"));
    assert_eq!(
        navigate_up_url("https://example.com/a/b/", 1).as_deref(),
        Some("https://example.com/a/")
    );
    assert_eq!(navigate_up_url("https://example.com/", 1), None);
    assert_eq!(navigate_up_url("https://example.com", 1), None);
    assert_eq!(navigate_up_url("about:blank", 1), None);
}

#[test]
fn navigate_root_keeps_scheme_and_authority() {
    assert_eq!(
        navigate_root_url("https://user@example.com:8080/a/b?q#f").as_deref(),
        Some("https://user@example.com:8080/")
    );
    assert_eq!(
        navigate_root_url("https://example.com").as_deref(),
        Some("https://example.com/")
    );
    assert_eq!(navigate_root_url("about:blank"), None);
}

#[test]
fn incdec_changes_the_last_number_of_the_default_segments() {
    let defaults = segments(&["path", "query"]);
    assert_eq!(
        incdec_url("https://example.com/page/2", 1, &defaults).as_deref(),
        Some("https://example.com/page/3")
    );
    assert_eq!(
        incdec_url("https://example.com/p?page=9", 1, &defaults).as_deref(),
        Some("https://example.com/p?page=10")
    );
    assert_eq!(
        incdec_url("https://example.com/a1?b=2", 5, &defaults).as_deref(),
        Some("https://example.com/a1?b=7")
    );
    // Leading zeros keep their width; values stop at zero.
    assert_eq!(
        incdec_url("https://example.com/img007.png", 1, &defaults).as_deref(),
        Some("https://example.com/img008.png")
    );
    assert_eq!(
        incdec_url("https://example.com/img010.png", -1, &defaults).as_deref(),
        Some("https://example.com/img009.png")
    );
    assert_eq!(
        incdec_url("https://example.com/p/100", -1, &defaults).as_deref(),
        Some("https://example.com/p/99")
    );
    assert_eq!(
        incdec_url("https://example.com/p/0", -3, &defaults).as_deref(),
        Some("https://example.com/p/0")
    );
    assert_eq!(incdec_url("https://example.com/about", 1, &defaults), None);
}

#[test]
fn incdec_honors_url_incdec_segments() {
    let defaults = segments(&["path", "query"]);
    // The anchor and host are not in the default segments.
    assert_eq!(
        incdec_url("https://example.com/page2#sec3", 1, &defaults).as_deref(),
        Some("https://example.com/page3#sec3")
    );
    assert_eq!(
        incdec_url("https://example.com/page2#sec3", 1, &segments(&["anchor"])).as_deref(),
        Some("https://example.com/page2#sec4")
    );
    assert_eq!(incdec_url("https://web2.example.com/", 1, &defaults), None);
    assert_eq!(
        incdec_url("https://web2.example.com/", 1, &segments(&["host"])).as_deref(),
        Some("https://web3.example.com/")
    );
    assert_eq!(incdec_url("http://localhost:8080/", 1, &defaults), None);
    assert_eq!(
        incdec_url("http://localhost:8080/", 1, &segments(&["port"])).as_deref(),
        Some("http://localhost:8081/")
    );
    assert_eq!(
        incdec_url("http://u:p4ss@h:80/", 1, &segments(&["port"])).as_deref(),
        Some("http://u:p4ss@h:81/")
    );
    assert_eq!(incdec_url("http://u:p4ss@h/", 1, &segments(&["host", "port"])), None);
    assert_eq!(
        incdec_url("http://[::1]:8080/x", -1, &segments(&["port"])).as_deref(),
        Some("http://[::1]:8079/x")
    );
    assert_eq!(incdec_url("https://example.com/page/2", 1, &[]), None);
}

#[test]
fn url_segment_ranges_split_every_part() {
    let url = "https://user@host.example:8080/a/b?q=1#frag";
    let parts: Vec<(&str, &str)> = url_segment_ranges(url)
        .into_iter()
        .map(|(name, range)| (name, &url[range]))
        .collect();
    assert_eq!(
        parts,
        vec![
            ("host", "host.example"),
            ("port", ":8080"),
            ("path", "/a/b"),
            ("query", "?q=1"),
            ("anchor", "#frag"),
        ]
    );
    let bare: Vec<(&str, &str)> = url_segment_ranges("example.com")
        .into_iter()
        .map(|(name, range)| (name, &"example.com"[range]))
        .collect();
    assert_eq!(bare[0], ("host", "example.com"));
    assert!(bare[1..].iter().all(|(_, text)| text.is_empty()));
}

// Fret keys sent to the page

fn hub_event(name: &str) -> crate::types::KeyEvent {
    fret_key_to_hub_event(name).unwrap_or_else(|| panic!("{name} maps to a key event"))
}

#[test]
fn named_keys_map_to_web_key_codes() {
    for (name, code) in [
        ("<Enter>", 0x0d),
        ("<CR>", 0x0d),
        ("<Tab>", 0x09),
        ("<BS>", 0x08),
        ("<Del>", 0x2e),
        ("<Ins>", 0x7e),
        ("<Esc>", 0x1b),
        ("<Space>", 0x20),
        ("<PgUp>", 0x21),
        ("<PageDown>", 0x22),
        ("<End>", 0x23),
        ("<Home>", 0x24),
        ("<Left>", 0x25),
        ("<Up>", 0x26),
        ("<Right>", 0x27),
        ("<Down>", 0x28),
        ("<F1>", 0x70),
        ("<F12>", 0x7b),
        ("<F13>", 0xb6),
        ("<F19>", 0xbc),
    ] {
        let event = hub_event(name);
        assert_eq!(event.key, code, "{name}");
        assert!(event.is_down && !event.repeat, "{name}");
    }
}

#[test]
fn key_events_carry_text_and_modifiers() {
    let enter = hub_event("<Enter>");
    assert_eq!((enter.code_point, enter.should_insert_text), ('\n' as u32, true));
    let tab = hub_event("<Tab>");
    assert_eq!((tab.code_point, tab.should_insert_text), ('\t' as u32, false));
    assert_eq!(tab.modifiers, 0);
    assert_eq!(hub_event("<S-Tab>").modifiers & input::MOD_SHIFT, input::MOD_SHIFT);

    let a = hub_event("a");
    assert_eq!(
        (a.key, a.code_point, a.should_insert_text, a.modifiers),
        (0, 'a' as u32, true, 0)
    );
    let ctrl_a = hub_event("<C-a>");
    assert_eq!(ctrl_a.modifiers, input::MOD_CTRL);
    assert!(!ctrl_a.should_insert_text);
    let alt_x = hub_event("<A-x>");
    assert_eq!(alt_x.modifiers, input::MOD_ALT);
    assert!(!alt_x.should_insert_text);
    assert_eq!(hub_event("<Meta-x>").modifiers, input::MOD_SUPER);
    assert!(hub_event("<Space>").should_insert_text);
    assert!(!hub_event("<C-Space>").should_insert_text);
    assert_eq!(hub_event("<C-S-Left>").modifiers, input::MOD_CTRL | input::MOD_SHIFT);
}

#[test]
fn unknown_keys_send_nothing() {
    assert!(fret_key_to_hub_event("<Bogus>").is_none());
    assert!(fret_key_to_hub_event("").is_none());
    assert!(fret_key_to_hub_event("<Enter").is_none());
}

// App runtime and startup

#[test]
fn startup_runs_lua_commands_then_cli_commands_and_logs_lua_notices() {
    let basedir = temp_basedir("startup-commands");
    fs::write(
        basedir.join("config/config.lua"),
        "fret.run('set tabs.width 300')\nfret.notify('loaded')\n",
    )
    .unwrap();
    let cli = CliOptions::parse_args([
        "--basedir".to_owned(),
        basedir.display().to_string(),
        ":open https://cli.example/".to_owned(),
    ])
    .unwrap();
    let app = init_app_runtime(&cli).unwrap();
    let runtime = app.borrow();
    assert_eq!(
        runtime.startup_commands,
        vec!["set tabs.width 300".to_owned(), "open https://cli.example/".to_owned()]
    );
    assert!(
        runtime
            .messages
            .iter()
            .any(|entry| entry.source == "lua" && entry.text == "loaded")
    );
    drop(runtime);
    let _ = fs::remove_dir_all(&basedir);
}

#[test]
fn startup_survives_a_broken_config_lua() {
    let basedir = temp_basedir("broken-lua");
    fs::write(
        basedir.join("config/config.lua"),
        "c.ui.theme = 'nord'\nthis is not lua\n",
    )
    .unwrap();
    let cli = CliOptions {
        basedir: Some(basedir.clone()),
        ..CliOptions::default()
    };
    let app = init_app_runtime(&cli).expect("a Lua error does not stop startup");
    let runtime = app.borrow();
    assert!(
        runtime
            .messages
            .iter()
            .any(|entry| entry.source == "lua" && entry.level == MessageLevel::Warning)
    );
    drop(runtime);
    let _ = fs::remove_dir_all(&basedir);
}

#[test]
fn message_log_keeps_the_newest_entries() {
    let basedir = temp_basedir("message-cap");
    let cli = CliOptions {
        basedir: Some(basedir.clone()),
        ..CliOptions::default()
    };
    let app = init_app_runtime(&cli).unwrap();
    let mut runtime = app.borrow_mut();
    runtime.messages.clear();
    for index in 0..MAX_MESSAGES + 5 {
        runtime.push_log(MessageLevel::Info, "test", index.to_string());
    }
    assert_eq!(runtime.messages.len(), MAX_MESSAGES);
    assert_eq!(runtime.messages[0].text, "5");
    assert_eq!(runtime.messages.last().unwrap().text, (MAX_MESSAGES + 4).to_string());
    drop(runtime);
    let _ = fs::remove_dir_all(&basedir);
}

fn startup_urls(label: &str, config_toml: &str, args: &[&str]) -> Vec<String> {
    let basedir = temp_basedir(label);
    fs::write(basedir.join("config/config.toml"), config_toml).unwrap();
    let mut cli = CliOptions::parse_args(args.iter().map(|arg| (*arg).to_owned())).unwrap();
    cli.basedir = Some(basedir.clone());
    let app = init_app_runtime(&cli).unwrap();
    let urls = resolve_startup_urls(&app, &cli);
    let _ = fs::remove_dir_all(&basedir);
    urls
}

#[test]
fn startup_urls_prefer_cli_urls_resolved_like_open() {
    assert_eq!(
        startup_urls(
            "cli-urls",
            "\"url.start_pages\" = [\"https://start.example/\"]\n\"url.searchengines\" = { g = \"https://www.google.com/search?q={}\" }\n",
            &["example.com", "g rust"],
        ),
        vec![
            "https://example.com".to_owned(),
            "https://www.google.com/search?q=rust".to_owned()
        ]
    );
}

#[test]
fn startup_urls_fall_back_to_start_pages_default_page_then_blank() {
    assert_eq!(
        startup_urls(
            "start-pages",
            "\"url.start_pages\" = [\"https://one.example/\", \"https://two.example/\"]\n",
            &[],
        ),
        vec!["https://one.example/".to_owned(), "https://two.example/".to_owned()]
    );
    assert_eq!(
        startup_urls(
            "default-page",
            "\"url.start_pages\" = []\n\"url.default_page\" = \"https://home.example/\"\n",
            &[],
        ),
        vec!["https://home.example/".to_owned()]
    );
    assert_eq!(
        startup_urls("blank", "\"url.start_pages\" = []\n\"url.default_page\" = \"\"\n", &[],),
        vec!["about:blank".to_owned()]
    );
}

#[test]
fn startup_urls_restore_the_auto_saved_session() {
    let basedir = temp_basedir("session-restore");
    fs::write(
        basedir.join("config/config.toml"),
        "\"session.auto_save\" = true\n\"url.start_pages\" = [\"https://start.example/\"]\n",
    )
    .unwrap();
    let cli = CliOptions {
        basedir: Some(basedir.clone()),
        ..CliOptions::default()
    };
    let app = init_app_runtime(&cli).unwrap();
    {
        let runtime = app.borrow();
        let tab = |url: &str| SessionTab {
            url: url.to_owned(),
            ..SessionTab::default()
        };
        let session = Session {
            windows: vec![
                SessionWindow {
                    tabs: vec![tab("https://a.example/"), tab("")],
                    ..SessionWindow::default()
                },
                SessionWindow {
                    tabs: vec![tab("https://b.example/")],
                    ..SessionWindow::default()
                },
            ],
            ..Session::default()
        };
        runtime
            .sessions
            .save(runtime.config.session_default_name(), &session)
            .unwrap();
    }
    assert_eq!(
        resolve_startup_urls(&app, &cli),
        vec!["https://a.example/".to_owned(), "https://b.example/".to_owned()]
    );
    // URLs on the command line win over the session.
    let with_url = CliOptions {
        urls: vec!["https://cli.example/".to_owned()],
        ..cli.clone()
    };
    assert_eq!(
        resolve_startup_urls(&app, &with_url),
        vec!["https://cli.example/".to_owned()]
    );
    let _ = fs::remove_dir_all(&basedir);
}

#[test]
fn startup_tabs_restore_metadata_favicons_and_lazy_flag() {
    let basedir = temp_basedir("session-lazy-restore");
    fs::write(
        basedir.join("config/config.toml"),
        "\"session.auto_save\" = true\n\"session.lazy_restore\" = true\n",
    )
    .unwrap();
    let cli = CliOptions {
        basedir: Some(basedir.clone()),
        ..CliOptions::default()
    };
    let app = init_app_runtime(&cli).unwrap();
    let favicon = FaviconBitmap {
        width: 1,
        height: 1,
        bgra: vec![1, 2, 3, 255],
    };
    {
        let runtime = app.borrow();
        let fav_key = runtime.sessions.save_favicon(&favicon).unwrap();
        let session = Session {
            windows: vec![SessionWindow {
                tabs: vec![
                    SessionTab {
                        url: "https://one.example/".to_owned(),
                        title: "One".to_owned(),
                        pinned: true,
                        active: false,
                        favicon_key: Some(fav_key.clone()),
                        ..SessionTab::default()
                    },
                    SessionTab {
                        url: "https://two.example/".to_owned(),
                        title: "Two".to_owned(),
                        pinned: false,
                        active: true,
                        favicon_key: Some(fav_key),
                        ..SessionTab::default()
                    },
                    SessionTab {
                        url: "https://three.example/".to_owned(),
                        title: "Three".to_owned(),
                        ..SessionTab::default()
                    },
                ],
                ..SessionWindow::default()
            }],
            ..Session::default()
        };
        runtime
            .sessions
            .save(runtime.config.session_default_name(), &session)
            .unwrap();
    }

    let tabs = resolve_startup_tabs(&app, &cli);
    assert_eq!(tabs.len(), 3);
    assert_eq!(tabs[0].url, "https://one.example/");
    assert_eq!(tabs[0].title, "One");
    assert!(tabs[0].pinned);
    assert!(!tabs[0].active);
    assert!(tabs[0].lazy);
    assert_eq!(tabs[0].favicon.as_ref(), Some(&favicon));

    assert_eq!(tabs[1].url, "https://two.example/");
    assert_eq!(tabs[1].title, "Two");
    assert!(tabs[1].active);
    assert!(!tabs[1].lazy);
    assert_eq!(tabs[1].favicon.as_ref(), Some(&favicon));

    assert_eq!(tabs[2].url, "https://three.example/");
    assert_eq!(tabs[2].title, "Three");
    assert!(tabs[2].lazy);
    assert!(tabs[2].favicon.is_none());

    // When lazy_restore is disabled, tabs still restore metadata/favicons but load eagerly.
    app.borrow_mut()
        .config
        .set("session.lazy_restore", SettingValue::Bool(false), None)
        .unwrap();
    let eager = resolve_startup_tabs(&app, &cli);
    assert!(eager.iter().all(|tab| !tab.lazy));
    assert_eq!(eager[0].favicon.as_ref(), Some(&favicon));

    let _ = fs::remove_dir_all(&basedir);
}

#[test]
fn startup_session_restores_muted_and_remaps_tab_groups_across_windows() {
    let basedir = temp_basedir("session-groups-mute");
    fs::write(
        basedir.join("config/config.toml"),
        "\"session.auto_save\" = true\n",
    )
    .unwrap();
    let cli = CliOptions {
        basedir: Some(basedir.clone()),
        ..CliOptions::default()
    };
    let app = init_app_runtime(&cli).unwrap();
    {
        let runtime = app.borrow();
        let session = Session {
            windows: vec![
                SessionWindow {
                    tabs: vec![
                        SessionTab {
                            url: "https://one.example/".to_owned(),
                            muted: true,
                            group_id: Some(1),
                            ..SessionTab::default()
                        },
                        SessionTab {
                            url: "https://orphan.example/".to_owned(),
                            group_id: Some(99),
                            ..SessionTab::default()
                        },
                    ],
                    groups: vec![TabGroupInfo {
                        id: 1,
                        name: "Work".to_owned(),
                        icon: None,
                        accent: 0x7aa2_f7ff,
                        collapsed: true,
                    }],
                    ..SessionWindow::default()
                },
                SessionWindow {
                    tabs: vec![SessionTab {
                        url: "https://two.example/".to_owned(),
                        muted: false,
                        group_id: Some(1),
                        ..SessionTab::default()
                    }],
                    groups: vec![TabGroupInfo {
                        id: 1,
                        name: "Reading".to_owned(),
                        icon: None,
                        accent: 0x9ece_6aff,
                        collapsed: false,
                    }],
                    ..SessionWindow::default()
                },
            ],
            ..Session::default()
        };
        runtime
            .sessions
            .save(runtime.config.session_default_name(), &session)
            .unwrap();
    }

    let restored = resolve_startup_session(&app, &cli);
    assert_eq!(restored.groups.len(), 2);
    assert_eq!(restored.groups[0].name, "Work");
    assert!(restored.groups[0].collapsed);
    assert_eq!(restored.groups[1].name, "Reading");
    assert_ne!(restored.groups[0].id, restored.groups[1].id);
    assert!(restored.tabs[0].muted);
    assert_eq!(restored.tabs[0].group_id, Some(restored.groups[0].id));
    assert_eq!(restored.tabs[1].group_id, None);
    assert!(!restored.tabs[2].muted);
    assert_eq!(restored.tabs[2].group_id, Some(restored.groups[1].id));

    let _ = fs::remove_dir_all(&basedir);
}
