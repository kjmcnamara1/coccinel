/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Keymap trie, URL-scoped bindings, unbind, continuations, and the Fret default keymap.

use super::*;

const URL: &str = "https://example.com/";

fn seq(spec: &str) -> Vec<FretKey> {
    parse_key_sequence(spec).unwrap_or_else(|e| panic!("bad keys {spec}: {e}"))
}

fn command_for(km: &Keymap, mode: Mode, keys: &str) -> Option<String> {
    match km.lookup(mode, &seq(keys), URL) {
        LookupResult::Exact(binding) => Some(binding.command.clone()),
        _ => None,
    }
}

// Default keymap (the entries that match Fret's documented defaults)

#[test]
fn default_normal_bindings_match_fret() {
    let km = Keymap::with_defaults();
    let expected = [
        ("j", "scroll down"),
        ("k", "scroll up"),
        ("h", "scroll left"),
        ("l", "scroll right"),
        ("gg", "scroll-to-perc 0"),
        ("G", "scroll-to-perc"),
        ("0", "scroll-to-perc --horizontal 0"),
        ("$", "scroll-to-perc --horizontal 100"),
        ("<Ctrl-d>", "scroll-page 0 0.5"),
        ("<Ctrl-u>", "scroll-page 0 -0.5"),
        ("<Ctrl-f>", "scroll-page 0 1"),
        ("<Ctrl-b>", "scroll-page 0 -1"),
        ("H", "back"),
        ("L", "forward"),
        ("r", "reload"),
        ("R", "reload -f"),
        ("o", "cmd-set-text -s :open"),
        ("O", "cmd-set-text -s :open -t"),
        ("f", "hint"),
        ("F", "hint all tab"),
        (";y", "hint links yank"),
        (";r", "hint --rapid links tab-bg"),
        (";t", "hint inputs"),
        (";I", "hint images tab"),
        (";d", "hint links download"),
        (";h", "hint all hover"),
        ("v", "mode-enter caret"),
        ("i", "mode-enter insert"),
        ("<Ctrl-v>", "mode-enter passthrough"),
        (":", "cmd-set-text :"),
        ("/", "cmd-set-text /"),
        ("?", "cmd-set-text ?"),
        ("n", "search-next"),
        ("N", "search-prev"),
        ("d", "tab-close"),
        ("D", "tab-undo"),
        ("u", "tab-unload"),
        ("<Ctrl-w>", "tab-close"),
        ("J", "tab-next"),
        ("K", "tab-prev"),
        ("gT", "tab-prev"),
        ("g0", "tab-focus 1"),
        ("g^", "tab-focus first-unpinned"),
        ("g$", "tab-focus -1"),
        ("ta", "adblock-toggle"),
        ("tb", "toggle-compact"),
        ("E", "tab-bar-collapse"),
        ("e", "tab-bar-focus"),
        ("wn", "workspace-new"),
        ("wr", "workspace-rename"),
        ("wd", "workspace-delete"),
        ("ws", "cmd-set-text -s :workspace-switch"),
        ("wj", "workspace-switch next"),
        ("wk", "workspace-switch prev"),
        ("w1", "workspace-switch 1"),
        ("w9", "workspace-switch 9"),
        ("tf", "fullscreen"),
        ("<Ctrl-PgDown>", "tab-next"),
        ("<Ctrl-PgUp>", "tab-prev"),
        ("<Ctrl-^>", "tab-focus last"),
        ("T", "cmd-set-text -s :tab-select"),
        ("gm", "tab-move"),
        ("gJ", "tab-move +"),
        ("gK", "tab-move -"),
        ("<Ctrl-p>", "tab-pin"),
        ("m", "bookmark-add"),
        ("b", "cmd-set-text -s :bookmark-load"),
        ("B", "cmd-set-text -s :bookmark-load -t"),
        ("`", "mode-enter set_mark"),
        ("'", "mode-enter jump_mark"),
        ("yy", "yank"),
        ("yt", "yank title"),
        ("yd", "yank domain"),
        ("p", "paste-open"),
        ("P", "paste-open -t"),
        ("+", "zoom-in"),
        ("-", "zoom-out"),
        ("sv", "vsplit"),
        ("ss", "split"),
        ("sc", "split-close"),
        ("<Alt-h>", "split-focus left"),
        ("<Alt-j>", "split-focus down"),
        ("<Alt-k>", "split-focus up"),
        ("<Alt-l>", "split-focus right"),
        ("wi", "devtools"),
        ("<F1>", "help"),
        ("ZQ", "quit"),
        ("gf", "view-source"),
        ("tm", "call-mute"),
    ];
    for (keys, command) in expected {
        assert_eq!(
            command_for(&km, Mode::Normal, keys).as_deref(),
            Some(command),
            "normal {keys}"
        );
    }
    for idx in 1..=8 {
        assert_eq!(
            command_for(&km, Mode::Normal, &format!("<Alt-{idx}>")),
            Some(format!("tab-focus {idx}"))
        );
    }
}

#[test]
fn default_macro_keys_enter_the_register_modes() {
    // Fret binds `q`/`@` to macro-record/macro-run; here they enter the register-prompt modes.
    let km = Keymap::with_defaults();
    assert_eq!(
        command_for(&km, Mode::Normal, "q").as_deref(),
        Some("mode-enter record_macro")
    );
    assert_eq!(
        command_for(&km, Mode::Normal, "@").as_deref(),
        Some("mode-enter run_macro")
    );
}

#[test]
fn default_insert_bindings_match_fret() {
    let km = Keymap::with_defaults();
    assert_eq!(
        command_for(&km, Mode::Insert, "<Escape>").as_deref(),
        Some("mode-leave")
    );
    assert_eq!(
        command_for(&km, Mode::Insert, "<Ctrl-e>").as_deref(),
        Some("open-editor")
    );
    // Plain text is not bound in insert mode.
    assert_eq!(km.lookup(Mode::Insert, &seq("j"), URL), LookupResult::Unbound);
}

#[test]
fn default_command_bindings_match_fret() {
    let km = Keymap::with_defaults();
    for (keys, command) in [
        ("<Return>", "command-accept"),
        ("<Escape>", "mode-leave"),
        ("<Tab>", "completion-item-focus next"),
        ("<Shift-Tab>", "completion-item-focus prev"),
        ("<Up>", "command-history-prev"),
        ("<Down>", "command-history-next"),
    ] {
        assert_eq!(
            command_for(&km, Mode::Command, keys).as_deref(),
            Some(command),
            "command {keys}"
        );
    }
}

#[test]
fn default_passthrough_hint_prompt_and_yesno_bindings_match_fret() {
    let km = Keymap::with_defaults();
    assert_eq!(
        command_for(&km, Mode::Passthrough, "<Shift-Escape>").as_deref(),
        Some("mode-leave")
    );
    assert_eq!(
        km.lookup(Mode::Passthrough, &seq("<Escape>"), URL),
        LookupResult::Unbound
    );
    assert_eq!(command_for(&km, Mode::Hint, "<Escape>").as_deref(), Some("mode-leave"));
    assert_eq!(command_for(&km, Mode::Hint, "<Return>").as_deref(), Some("hint-follow"));
    assert_eq!(
        command_for(&km, Mode::Prompt, "<Escape>").as_deref(),
        Some("mode-leave")
    );
    assert_eq!(
        command_for(&km, Mode::Prompt, "<Return>").as_deref(),
        Some("prompt-accept")
    );
    for (keys, command) in [
        ("<Escape>", "mode-leave"),
        ("<Return>", "prompt-accept"),
        ("y", "prompt-accept yes"),
        ("n", "prompt-accept no"),
    ] {
        assert_eq!(
            command_for(&km, Mode::YesNo, keys).as_deref(),
            Some(command),
            "yesno {keys}"
        );
    }
}

#[test]
fn register_modes_bind_only_escape() {
    let km = Keymap::with_defaults();
    for mode in [Mode::SetMark, Mode::JumpMark, Mode::RecordMacro, Mode::RunMacro] {
        let bindings = km.list_bindings(Some(mode));
        assert_eq!(bindings.len(), 1, "mode {mode:?}");
        assert_eq!(bindings[0].keys_display, "<Escape>");
        assert_eq!(bindings[0].command, "mode-leave");
    }
}

#[test]
fn default_caret_bindings_cover_fret_motions() {
    let km = Keymap::with_defaults();
    for keys in [
        "h", "j", "k", "l", "w", "b", "e", "0", "$", "gg", "G", "v", "V", "y", "<Escape>",
    ] {
        assert!(command_for(&km, Mode::Caret, keys).is_some(), "caret {keys}");
    }
}

#[test]
fn every_default_binding_has_a_description_and_default_origin() {
    let km = Keymap::with_defaults();
    let all = km.list_bindings(None);
    assert!(!all.is_empty());
    for binding in &all {
        assert_eq!(binding.origin, BindingOrigin::Default, "{binding:?}");
        assert!(binding.desc.as_deref().is_some_and(|d| !d.is_empty()), "{binding:?}");
        assert!(binding.pattern.is_none());
        assert_eq!(binding.keys_display, format_key_sequence(&binding.keys));
    }
    // Every one of the 12 modes has at least one default binding.
    for mode in Mode::ALL {
        assert!(!km.list_bindings(Some(mode)).is_empty(), "mode {mode:?}");
    }
}

#[test]
fn default_bindings_never_shadow_each_other_with_a_prefix() {
    // An exact binding that is also a prefix would make its continuations unreachable.
    let km = Keymap::with_defaults();
    for binding in km.list_bindings(None) {
        for len in 1..binding.keys.len() {
            assert!(
                !matches!(
                    km.lookup(binding.mode, &binding.keys[..len], URL),
                    LookupResult::Exact(_)
                ),
                "{:?} {} is shadowed by its prefix",
                binding.mode,
                binding.keys_display
            );
        }
    }
}

#[test]
fn default_bindings_are_listed_in_deterministic_order() {
    let a = Keymap::with_defaults().list_bindings(None);
    let b = Keymap::with_defaults().list_bindings(None);
    assert_eq!(a, b);
    // Grouped by mode in Mode::ALL order.
    let modes: Vec<Mode> = a.iter().map(|binding| binding.mode).collect();
    let mut order = modes.clone();
    order.dedup();
    let expected: Vec<Mode> = Mode::ALL.into_iter().filter(|mode| modes.contains(mode)).collect();
    assert_eq!(order, expected);
}

// Trie lookup

#[test]
fn lookup_reports_exact_prefix_and_unbound() {
    let km = Keymap::with_defaults();
    assert!(matches!(
        km.lookup(Mode::Normal, &seq("gg"), URL),
        LookupResult::Exact(_)
    ));
    assert_eq!(km.lookup(Mode::Normal, &seq("g"), URL), LookupResult::Prefix);
    assert_eq!(km.lookup(Mode::Normal, &seq(";"), URL), LookupResult::Prefix);
    assert_eq!(km.lookup(Mode::Normal, &seq("gq"), URL), LookupResult::Unbound);
    assert_eq!(km.lookup(Mode::Normal, &seq("ggg"), URL), LookupResult::Unbound);
    assert_eq!(km.lookup(Mode::Normal, &[], URL), LookupResult::Unbound);
}

#[test]
fn lookup_in_an_empty_keymap_is_unbound() {
    let km = Keymap::new();
    for mode in Mode::ALL {
        assert_eq!(km.lookup(mode, &seq("j"), URL), LookupResult::Unbound);
        assert!(km.continuations(mode, &[], URL, &[]).is_empty());
        assert!(km.list_bindings(Some(mode)).is_empty());
    }
}

#[test]
fn modes_have_separate_tries() {
    let mut km = Keymap::new();
    km.bind(Mode::Insert, "j", "zoom-in", None, None, BindingOrigin::Config)
        .unwrap();
    assert!(matches!(
        km.lookup(Mode::Insert, &seq("j"), URL),
        LookupResult::Exact(_)
    ));
    assert_eq!(km.lookup(Mode::Normal, &seq("j"), URL), LookupResult::Unbound);
}

#[test]
fn bind_replaces_existing_binding_and_records_metadata() {
    let mut km = Keymap::with_defaults();
    km.bind(
        Mode::Normal,
        "<C-x>",
        "zoom-in",
        Some("Zoom".to_owned()),
        None,
        BindingOrigin::Lua,
    )
    .unwrap();
    let LookupResult::Exact(binding) = km.lookup(Mode::Normal, &seq("<Ctrl-x>"), URL) else {
        panic!("expected exact binding");
    };
    assert_eq!(binding.command, "zoom-in");
    assert_eq!(binding.desc.as_deref(), Some("Zoom"));
    assert_eq!(binding.origin, BindingOrigin::Lua);
    assert_eq!(binding.keys_display, "<Ctrl-x>");
    assert_eq!(binding.mode, Mode::Normal);
}

#[test]
fn bind_normalizes_key_aliases_to_one_entry() {
    let mut km = Keymap::new();
    km.bind(Mode::Normal, "<C-S-Tab>", "tab-prev", None, None, BindingOrigin::Config)
        .unwrap();
    km.bind(
        Mode::Normal,
        "<Ctrl-Shift-Tab>",
        "tab-next",
        None,
        None,
        BindingOrigin::Config,
    )
    .unwrap();
    assert_eq!(km.list_bindings(Some(Mode::Normal)).len(), 1);
    assert_eq!(
        command_for(&km, Mode::Normal, "<Control-Shift-tab>").as_deref(),
        Some("tab-next")
    );
}

#[test]
fn bind_rejects_invalid_key_notation() {
    let mut km = Keymap::new();
    assert_eq!(
        km.bind(Mode::Normal, "", "zoom-in", None, None, BindingOrigin::Config),
        Err(KeyParseError::Empty)
    );
    assert!(matches!(
        km.bind(Mode::Normal, "<Ctrl-", "zoom-in", None, None, BindingOrigin::Config),
        Err(KeyParseError::UnterminatedAngleBracket(_))
    ));
    assert!(matches!(
        km.bind(Mode::Normal, "<Hyper-x>", "zoom-in", None, None, BindingOrigin::Config),
        Err(KeyParseError::UnknownKey(_))
    ));
    assert!(km.list_bindings(None).is_empty());
}

#[test]
fn binding_a_prefix_of_an_existing_chain_makes_it_exact() {
    let mut km = Keymap::with_defaults();
    km.bind(Mode::Normal, "g", "zoom-in", None, None, BindingOrigin::Config)
        .unwrap();
    // The exact match wins; the `g?` chains become unreachable through lookup.
    assert!(matches!(
        km.lookup(Mode::Normal, &seq("g"), URL),
        LookupResult::Exact(_)
    ));
    assert!(matches!(
        km.lookup(Mode::Normal, &seq("gg"), URL),
        LookupResult::Exact(_)
    ));
}

// Unbind

#[test]
fn unbind_removes_global_binding_and_reports_whether_it_existed() {
    let mut km = Keymap::with_defaults();
    assert_eq!(km.unbind(Mode::Normal, "d", None), Ok(true));
    assert_eq!(km.lookup(Mode::Normal, &seq("d"), URL), LookupResult::Unbound);
    assert_eq!(km.unbind(Mode::Normal, "d", None), Ok(false));
    assert_eq!(km.unbind(Mode::Normal, "zq", None), Ok(false));
    assert!(km.unbind(Mode::Normal, "<Ctrl-", None).is_err());
}

#[test]
fn unbinding_every_chain_under_a_prefix_makes_the_prefix_unbound() {
    let mut km = Keymap::new();
    km.bind(Mode::Normal, "zj", "zoom-in", None, None, BindingOrigin::Config)
        .unwrap();
    km.bind(Mode::Normal, "zk", "zoom-out", None, None, BindingOrigin::Config)
        .unwrap();
    assert_eq!(km.lookup(Mode::Normal, &seq("z"), URL), LookupResult::Prefix);
    km.unbind(Mode::Normal, "zj", None).unwrap();
    assert_eq!(km.lookup(Mode::Normal, &seq("z"), URL), LookupResult::Prefix);
    km.unbind(Mode::Normal, "zk", None).unwrap();
    assert_eq!(km.lookup(Mode::Normal, &seq("z"), URL), LookupResult::Unbound);
}

#[test]
fn unbind_of_a_mode_with_no_bindings_is_false() {
    let mut km = Keymap::new();
    assert_eq!(km.unbind(Mode::Caret, "j", None), Ok(false));
}

#[test]
fn apply_config_bindings_binds_and_unbinds() {
    let mut km = Keymap::with_defaults();
    let mut map = BTreeMap::new();
    map.insert("<Space>t".to_owned(), "tab-next".to_owned());
    map.insert("d".to_owned(), "   ".to_owned());
    map.insert("<Bogus".to_owned(), "zoom-in".to_owned());
    km.apply_config_bindings(Mode::Normal, &map, BindingOrigin::Autoconfig);
    let LookupResult::Exact(binding) = km.lookup(Mode::Normal, &seq("<Space>t"), URL) else {
        panic!("expected <Space>t binding");
    };
    assert_eq!(binding.origin, BindingOrigin::Autoconfig);
    assert!(binding.desc.is_none());
    assert_eq!(km.lookup(Mode::Normal, &seq("d"), URL), LookupResult::Unbound);
}

#[test]
fn binding_origin_names() {
    assert_eq!(BindingOrigin::Default.as_str(), "default");
    assert_eq!(BindingOrigin::Config.as_str(), "config");
    assert_eq!(BindingOrigin::Autoconfig.as_str(), "autoconfig");
    assert_eq!(BindingOrigin::Lua.as_str(), "lua");
}

// URL-pattern bindings

#[test]
fn latest_matching_scoped_binding_wins() {
    let mut km = Keymap::with_defaults();
    km.bind(
        Mode::Normal,
        "j",
        "zoom-in",
        None,
        Some("*://*.example.com/*".to_owned()),
        BindingOrigin::Config,
    )
    .unwrap();
    km.bind(
        Mode::Normal,
        "j",
        "zoom-out",
        None,
        Some("*://docs.example.com/*".to_owned()),
        BindingOrigin::Lua,
    )
    .unwrap();
    let lookup = |url: &str| match km.lookup(Mode::Normal, &seq("j"), url) {
        LookupResult::Exact(binding) => binding.command.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(lookup("https://docs.example.com/a"), "zoom-out");
    assert_eq!(lookup("https://www.example.com/a"), "zoom-in");
    assert_eq!(lookup("https://other.test/"), "scroll down");
}

#[test]
fn rebinding_the_same_pattern_replaces_it() {
    let mut km = Keymap::new();
    let pattern = Some("*://a.test/*".to_owned());
    km.bind(
        Mode::Normal,
        "j",
        "zoom-in",
        None,
        pattern.clone(),
        BindingOrigin::Config,
    )
    .unwrap();
    km.bind(Mode::Normal, "j", "zoom-out", None, pattern, BindingOrigin::Config)
        .unwrap();
    assert_eq!(km.list_bindings(Some(Mode::Normal)).len(), 1);
}

#[test]
fn scoped_binding_without_global_is_unbound_elsewhere() {
    let mut km = Keymap::new();
    km.bind(
        Mode::Normal,
        "Q",
        "zoom-in",
        None,
        Some("*://a.test/*".to_owned()),
        BindingOrigin::Lua,
    )
    .unwrap();
    assert!(matches!(
        km.lookup(Mode::Normal, &seq("Q"), "https://a.test/x"),
        LookupResult::Exact(_)
    ));
    assert_eq!(
        km.lookup(Mode::Normal, &seq("Q"), "https://b.test/x"),
        LookupResult::Unbound
    );
}

#[test]
fn unbind_with_pattern_removes_only_that_scope() {
    let mut km = Keymap::with_defaults();
    km.bind(
        Mode::Normal,
        "j",
        "zoom-in",
        None,
        Some("*://a.test/*".to_owned()),
        BindingOrigin::Lua,
    )
    .unwrap();
    assert_eq!(km.unbind(Mode::Normal, "j", Some("*://b.test/*")), Ok(false));
    assert_eq!(km.unbind(Mode::Normal, "j", Some("*://a.test/*")), Ok(true));
    assert_eq!(
        match km.lookup(Mode::Normal, &seq("j"), "https://a.test/x") {
            LookupResult::Exact(binding) => binding.command.clone(),
            other => panic!("{other:?}"),
        },
        "scroll down"
    );
    // Unbinding the global binding keeps scoped ones.
    km.bind(
        Mode::Normal,
        "j",
        "zoom-in",
        None,
        Some("*://a.test/*".to_owned()),
        BindingOrigin::Lua,
    )
    .unwrap();
    assert_eq!(km.unbind(Mode::Normal, "j", None), Ok(true));
    assert!(matches!(
        km.lookup(Mode::Normal, &seq("j"), "https://a.test/x"),
        LookupResult::Exact(_)
    ));
    assert_eq!(km.lookup(Mode::Normal, &seq("j"), URL), LookupResult::Unbound);
}

#[test]
fn list_bindings_includes_scoped_bindings_with_their_pattern() {
    let mut km = Keymap::new();
    km.bind(
        Mode::Normal,
        "j",
        "zoom-in",
        None,
        Some("*://a.test/*".to_owned()),
        BindingOrigin::Lua,
    )
    .unwrap();
    km.bind(Mode::Normal, "j", "scroll down", None, None, BindingOrigin::Config)
        .unwrap();
    let bindings = km.list_bindings(Some(Mode::Normal));
    assert_eq!(bindings.len(), 2);
    assert!(bindings.iter().any(|b| b.pattern.as_deref() == Some("*://a.test/*")));
    assert!(bindings.iter().any(|b| b.pattern.is_none()));
}

// Glob matching

#[test]
fn glob_matches_edge_cases() {
    assert!(glob_matches("", ""));
    assert!(!glob_matches("", "a"));
    assert!(glob_matches("*", ""));
    assert!(glob_matches("**", "abc"));
    assert!(glob_matches("a*c", "ac"));
    assert!(glob_matches("a*c", "abbbc"));
    assert!(!glob_matches("a*c", "abcd"));
    assert!(glob_matches("*.example.com", "a.b.example.com"));
    assert!(glob_matches("?", "é"));
    assert!(!glob_matches("?", ""));
    // Matching is case sensitive.
    assert!(!glob_matches("ABC", "abc"));
    assert!(glob_matches("https://example.com/*", "https://example.com/"));
}

// Continuations (keyhints)

#[test]
fn continuations_list_full_suffixes_sorted_with_descriptions() {
    let km = Keymap::with_defaults();
    let entries = km.continuations(Mode::Normal, &seq(";"), URL, &[]);
    let suffixes: Vec<&str> = entries.iter().map(|e| e.suffix.as_str()).collect();
    let mut sorted = suffixes.clone();
    sorted.sort_by(|a, b| a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()).then_with(|| b.cmp(a)));
    assert_eq!(suffixes, sorted);
    assert!(suffixes.contains(&"y"));
    assert!(suffixes.contains(&"I"));
    let y = entries.iter().find(|e| e.suffix == "y").unwrap();
    assert_eq!(y.desc, "Yank link URL");
}

#[test]
fn continuations_sort_case_insensitively_with_pairs_adjacent() {
    let mut km = Keymap::new();
    for (keys, cmd) in [("gD", "zoom-out"), ("gb", "back"), ("gd", "zoom-in"), ("gA", "forward")] {
        km.bind(Mode::Normal, keys, cmd, None, None, BindingOrigin::Config)
            .unwrap();
    }
    let entries = km.continuations(Mode::Normal, &seq("g"), URL, &[]);
    let suffixes: Vec<&str> = entries.iter().map(|e| e.suffix.as_str()).collect();
    assert_eq!(suffixes, vec!["A", "b", "d", "D"]);
}

#[test]
fn continuations_include_deeper_chains_and_fall_back_to_command_text() {
    let mut km = Keymap::new();
    km.bind(Mode::Normal, "zab", "zoom-in", None, None, BindingOrigin::Config)
        .unwrap();
    let entries = km.continuations(Mode::Normal, &seq("z"), URL, &[]);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].suffix, "ab");
    assert_eq!(entries[0].desc, "zoom-in");
}

#[test]
fn continuations_for_unknown_prefix_are_empty() {
    let km = Keymap::with_defaults();
    assert!(km.continuations(Mode::Normal, &seq("Zx"), URL, &[]).is_empty());
}

#[test]
fn continuations_blacklist_matches_whole_chain_or_suffix() {
    let km = Keymap::with_defaults();
    let all_g = km.continuations(Mode::Normal, &seq("g"), URL, &["g*".to_owned()]);
    assert!(all_g.is_empty());
    let no_tabs = km.continuations(Mode::Normal, &seq("g"), URL, &["?T".to_owned(), "t".to_owned()]);
    let suffixes: Vec<&str> = no_tabs.iter().map(|e| e.suffix.as_str()).collect();
    assert!(!suffixes.contains(&"T"));
    assert!(!suffixes.contains(&"t"));
    assert!(suffixes.contains(&"g"));
}

#[test]
fn continuations_include_url_scoped_bindings_only_on_matching_urls() {
    let mut km = Keymap::with_defaults();
    km.bind(
        Mode::Normal,
        "gz",
        "zoom-in",
        None,
        Some("*://a.test/*".to_owned()),
        BindingOrigin::Lua,
    )
    .unwrap();
    let has_z = |url: &str| {
        km.continuations(Mode::Normal, &seq("g"), url, &[])
            .iter()
            .any(|e| e.suffix == "z")
    };
    assert!(has_z("https://a.test/1"));
    assert!(!has_z(URL));
}
