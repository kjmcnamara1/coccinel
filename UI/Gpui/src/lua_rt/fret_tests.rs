/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Coverage of the Fret `fret.*` Lua API, plugin system and permission sandbox.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crate::contract::{
    FloatPosition, LuaAction, LuaEvent, LuaHostSnapshot, MessageLevel, Mode, OpenTarget, PanelSide, SettingValue,
};

use super::pack::satisfies_fret_version;
use super::spawn::split_command_line;
use super::{
    LuaRuntime, LuaRuntimeConfig, PackLock, PluginPermissions, PluginStatus, generate_lua_types, parse_plugin_manifest,
    parse_plugins_toml,
};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

struct Tmp {
    path: PathBuf,
}

impl Tmp {
    fn new(label: &str) -> Self {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("fret_fret_{label}_{}_{id}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join("config")).unwrap();
        fs::create_dir_all(path.join("data")).unwrap();
        Self { path }
    }

    fn config_dir(&self) -> PathBuf {
        self.path.join("config")
    }

    fn data_dir(&self) -> PathBuf {
        self.path.join("data")
    }

    fn config(&self) -> LuaRuntimeConfig {
        LuaRuntimeConfig::new(self.config_dir(), self.data_dir())
    }

    fn runtime(&self) -> LuaRuntime {
        LuaRuntime::new(self.config()).unwrap()
    }

    /// Writes a plugin directory with an optional manifest and `files` relative to it.
    fn plugin(&self, name: &str, manifest: Option<&str>, files: &[(&str, &str)]) -> PathBuf {
        let dir = self.path.join("plugins-src").join(name);
        fs::create_dir_all(&dir).unwrap();
        if let Some(m) = manifest {
            fs::write(dir.join("plugin.toml"), m).unwrap();
        }
        for (rel, body) in files {
            let p = dir.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, body).unwrap();
        }
        dir
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn lua_path(p: &Path) -> String {
    format!("{:?}", p.to_string_lossy())
}

fn eval(rt: &mut LuaRuntime, src: &str) -> Vec<LuaAction> {
    rt.eval_chunk("test", src)
        .unwrap_or_else(|e| panic!("eval failed: {e}"))
}

fn eval_err(rt: &mut LuaRuntime, src: &str) -> String {
    rt.eval_chunk("test", src).expect_err("expected Lua error").to_string()
}

fn notes(actions: &[LuaAction]) -> Vec<String> {
    actions
        .iter()
        .filter_map(|a| match a {
            LuaAction::Notify { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn fields(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
}

fn snapshot(url: &str) -> LuaHostSnapshot {
    LuaHostSnapshot {
        url: url.to_owned(),
        title: "T".to_owned(),
        mode: Mode::Normal,
        count: None,
        tabs: Vec::new(),
    }
}

/// Registers one plugin from `dir` under `name` and loads eager plugins.
fn add_and_load(rt: &mut LuaRuntime, dir: &Path, name: &str) -> anyhow::Result<Vec<LuaAction>> {
    eval(
        rt,
        &format!("fret.pack.add({{ dir = {}, name = {name:?} }})", lua_path(dir)),
    );
    rt.load_eager_plugins()
}

fn poll_async_until(rt: &mut LuaRuntime, count: usize) -> Vec<LuaAction> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut out = Vec::new();
    while notes(&out).len() < count && Instant::now() < deadline {
        out.extend(rt.poll_async());
        thread::sleep(Duration::from_millis(5));
    }
    out
}

// --- Settings, themes, and runtime metadata -------------------------------------------------------

#[test]
fn rt_set_without_pattern_updates_cache_and_with_pattern_does_not() {
    let tmp = Tmp::new("set_cache");
    let mut rt = tmp.runtime();
    rt.set_cached_setting("zoom.default", SettingValue::Int(100));
    let actions = eval(
        &mut rt,
        r#"
        fret.set("zoom.default", 90, "*.example.com")
        assert(fret.get("zoom.default") == 100)
        fret.set("zoom.default", 110)
        assert(fret.get("zoom.default") == 110)
        "#,
    );
    assert_eq!(
        actions,
        vec![
            LuaAction::SetSetting {
                name: "zoom.default".to_owned(),
                value: SettingValue::Int(90),
                pattern: Some("*.example.com".to_owned()),
            },
            LuaAction::SetSetting {
                name: "zoom.default".to_owned(),
                value: SettingValue::Int(110),
                pattern: None,
            },
        ]
    );
}

#[test]
fn rt_get_unknown_setting_returns_nil() {
    let tmp = Tmp::new("get_nil");
    let mut rt = tmp.runtime();
    eval(&mut rt, r#"assert(fret.get("no.such.setting") == nil)"#);
}

#[test]
fn rt_set_converts_every_lua_value_type() {
    let tmp = Tmp::new("set_types");
    let mut rt = tmp.runtime();
    let actions = eval(
        &mut rt,
        r#"
        fret.set("a.bool", true)
        fret.set("a.int", 7)
        fret.set("a.whole_float", 2.0)
        fret.set("a.float", 1.5)
        fret.set("a.string", "x")
        fret.set("a.list", { "one", "two" })
        fret.set("a.empty_list", {})
        fret.set("url.searchengines", {})
        fret.set("a.map", { k = "v", n = 3 })
        "#,
    );
    let values: Vec<SettingValue> = actions
        .into_iter()
        .map(|a| match a {
            LuaAction::SetSetting { value, .. } => value,
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    assert_eq!(
        values,
        vec![
            SettingValue::Bool(true),
            SettingValue::Int(7),
            SettingValue::Int(2),
            SettingValue::Float(1.5),
            SettingValue::String("x".to_owned()),
            SettingValue::StringList(vec!["one".to_owned(), "two".to_owned()]),
            SettingValue::StringList(Vec::new()),
            SettingValue::StringMap(BTreeMap::new()),
            SettingValue::StringMap(BTreeMap::from([
                ("k".to_owned(), "v".to_owned()),
                ("n".to_owned(), "3".to_owned()),
            ])),
        ]
    );
}

#[test]
fn rt_set_rejects_unsupported_values() {
    let tmp = Tmp::new("set_bad");
    let mut rt = tmp.runtime();
    let err = eval_err(&mut rt, r#"fret.set("a.b", function() end)"#);
    assert!(err.contains("unsupported Lua value type"), "{err}");
    let err = eval_err(&mut rt, r#"fret.set("a.b", { {} })"#);
    assert!(err.contains("expected scalar value"), "{err}");
}

#[test]
fn rt_theme_defines_palette_and_optional_colors() {
    let tmp = Tmp::new("theme");
    let mut rt = tmp.runtime();
    let actions = eval(
        &mut rt,
        r##"fret.theme("my-theme_2", { palette = { base = "#000000" } })"##,
    );
    match &actions[..] {
        [LuaAction::DefineTheme { name, spec }] => {
            assert_eq!(name, "my-theme_2");
            assert_eq!(spec.palette.get("base").map(String::as_str), Some("#000000"));
            assert!(spec.colors.is_empty());
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(eval_err(&mut rt, r#"fret.theme("bad name", { palette = {} })"#).contains("invalid theme name"));
    assert!(eval_err(&mut rt, r#"fret.theme("t", { palette = {}, colors = "x" })"#).contains("colors"));
}

#[test]
fn rt_exposes_platform_version_and_directories() {
    let tmp = Tmp::new("meta");
    let mut cfg = tmp.config();
    cfg.version = "1.2.3".to_owned();
    let mut rt = LuaRuntime::new(cfg).unwrap();
    eval(
        &mut rt,
        &format!(
            r#"
            assert(fret.version == "1.2.3")
            assert(fret.config_dir == {})
            assert(fret.data_dir == {})
            assert(fret.platform == "linux" or fret.platform == "macos" or fret.platform == "windows")
            "#,
            lua_path(&tmp.config_dir()),
            lua_path(&tmp.data_dir())
        ),
    );
}

#[test]
fn fret_global_replaces_rt_and_hb_in_config_and_in_plugins() {
    let tmp = Tmp::new("fret_global");
    let mut rt = tmp.runtime();
    eval(
        &mut rt,
        "assert(hb == nil and rt == nil and fret ~= nil and type(fret.set) == 'function')",
    );
    let dir = tmp.plugin(
        "fretplug",
        None,
        &[(
            "plugin/init.lua",
            r#"assert(hb == nil and rt == nil and fret ~= nil); fret.notify("fret ok")"#,
        )],
    );
    let actions = add_and_load(&mut rt, &dir, "fretplug").unwrap();
    assert_eq!(notes(&actions), vec!["fret ok"]);
}

// --- Config proxy (`c.*`) -------------------------------------------------------------------------

#[test]
fn config_proxy_assignment_equals_rt_set() {
    let tmp = Tmp::new("proxy_set");
    let mut rt = tmp.runtime();
    let actions = eval(
        &mut rt,
        r#"
        c.hints.chars = "asdf"
        fret.set("hints.chars", "asdf")
        assert(fret.get("hints.chars") == "asdf")
        assert(c.hints.chars == "asdf")
        "#,
    );
    assert_eq!(actions.len(), 2);
    assert_eq!(actions[0], actions[1]);
}

#[test]
fn config_proxy_whole_map_assignment_works() {
    let tmp = Tmp::new("proxy_map");
    let mut rt = tmp.runtime();
    let actions = eval(
        &mut rt,
        r#"
        c.url.searchengines = { DEFAULT = "https://duck.test/?q={}" }
        assert(c.url.searchengines.DEFAULT == "https://duck.test/?q={}")
        assert(type(tostring(c.url)) == "string")
        "#,
    );
    assert!(actions.contains(&LuaAction::SetSetting {
        name: "url.searchengines".to_owned(),
        value: SettingValue::StringMap(BTreeMap::from([(
            "DEFAULT".to_owned(),
            "https://duck.test/?q={}".to_owned()
        )])),
        pattern: None,
    }));
}

#[test]
fn config_proxy_reads_values_seeded_by_host() {
    let tmp = Tmp::new("proxy_seed");
    let mut rt = tmp.runtime();
    rt.seed_settings(BTreeMap::from([
        ("tabs.show".to_owned(), SettingValue::Bool(false)),
        (
            "statusbar.widgets".to_owned(),
            SettingValue::StringList(vec!["url".to_owned()]),
        ),
    ]));
    eval(
        &mut rt,
        r#"
        assert(c.tabs.show == false)
        assert(c.statusbar.widgets[1] == "url")
        assert(fret.get("statusbar.widgets")[1] == "url")
        "#,
    );
}

// --- Key bindings ---------------------------------------------------------------------------------

#[test]
fn rt_bind_string_command_defaults_to_normal_and_accepts_mode() {
    let tmp = Tmp::new("bind");
    let mut rt = tmp.runtime();
    let actions = eval(
        &mut rt,
        r#"
        assert(fret.bind("J", "tab-next") == "tab-next")
        fret.bind("<Ctrl-e>", "edit", "insert")
        fret.unbind("<Ctrl-e>", "insert")
        "#,
    );
    assert_eq!(
        actions,
        vec![
            LuaAction::BindKey {
                mode: Mode::Normal,
                keys: "J".to_owned(),
                command: "tab-next".to_owned(),
                desc: None,
                pattern: None,
            },
            LuaAction::BindKey {
                mode: Mode::Insert,
                keys: "<Ctrl-e>".to_owned(),
                command: "edit".to_owned(),
                desc: None,
                pattern: None,
            },
            LuaAction::UnbindKey {
                mode: Mode::Insert,
                keys: "<Ctrl-e>".to_owned(),
            },
        ]
    );
}

#[test]
fn rt_bind_rejects_unknown_mode_and_bad_rhs() {
    let tmp = Tmp::new("bind_bad");
    let mut rt = tmp.runtime();
    assert!(eval_err(&mut rt, r#"fret.bind("x", "cmd", "nope")"#).contains("unknown mode"));
    assert!(eval_err(&mut rt, r#"fret.bind("x", 42)"#).contains("binding rhs"));
    assert!(eval_err(&mut rt, r#"fret.unbind("x", "nope")"#).contains("unknown mode"));
}

#[test]
fn keymap_set_accepts_every_fret_mode_name() {
    let tmp = Tmp::new("modes");
    let mut rt = tmp.runtime();
    let names = [
        "normal",
        "insert",
        "command",
        "passthrough",
        "hint",
        "prompt",
        "yesno",
        "set_mark",
        "jump_mark",
        "record_macro",
        "run_macro",
        "caret",
    ];
    let list = names.iter().map(|n| format!("{n:?}")).collect::<Vec<_>>().join(", ");
    let actions = eval(&mut rt, &format!(r#"fret.keymap.set({{ {list} }}, "<F2>", "reload")"#));
    let modes: Vec<Mode> = actions
        .iter()
        .map(|a| match a {
            LuaAction::BindKey { mode, command, .. } => {
                assert_eq!(command, "reload");
                *mode
            }
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    assert_eq!(modes.len(), names.len());
    for (mode, name) in modes.iter().zip(names) {
        assert_eq!(mode.as_str(), name);
    }
}

#[test]
fn keymap_del_single_mode_string() {
    let tmp = Tmp::new("keymap_del");
    let mut rt = tmp.runtime();
    let actions = eval(&mut rt, r#"fret.keymap.del("caret", "v")"#);
    assert_eq!(
        actions,
        vec![LuaAction::UnbindKey {
            mode: Mode::Caret,
            keys: "v".to_owned(),
        }]
    );
}

#[test]
fn invoke_lua_call_unknown_id_and_callback_error_are_reported() {
    let tmp = Tmp::new("lua_call");
    let mut rt = tmp.runtime();
    assert!(
        rt.invoke_lua_call(999_999)
            .unwrap_err()
            .to_string()
            .contains("unknown lua-call")
    );
    let actions = eval(&mut rt, r#"fret.bind("x", function() error("boom") end)"#);
    let id = match &actions[..] {
        [LuaAction::BindKey { command, .. }] => command.strip_prefix("lua-call ").unwrap().parse::<u64>().unwrap(),
        other => panic!("unexpected {other:?}"),
    };
    let err = rt.invoke_lua_call(id).unwrap_err().to_string();
    assert!(
        err.contains(&format!("lua-call {id} error")) && err.contains("boom"),
        "{err}"
    );
}

// --- Commands -------------------------------------------------------------------------------------

#[test]
fn rt_command_validates_name_and_options() {
    let tmp = Tmp::new("cmd_bad");
    let mut rt = tmp.runtime();
    assert!(eval_err(&mut rt, r#"fret.command("bad name", function() end)"#).contains("invalid command name"));
    assert!(eval_err(&mut rt, r#"fret.command("", function() end)"#).contains("invalid command name"));
    assert!(eval_err(&mut rt, r#"fret.command("ok", function() end, 5)"#).contains("command opts must be"));
}

#[test]
fn rt_command_desc_table_without_complete_and_reregister_replaces() {
    let tmp = Tmp::new("cmd_desc");
    let mut rt = tmp.runtime();
    eval(
        &mut rt,
        r#"
        fret.command("say", function(a) fret.notify("v1 " .. a) end, { desc = "First" })
        fret.command("say", function(a) fret.notify("v2 " .. a) end, { desc = "Second" })
        "#,
    );
    assert_eq!(rt.list_commands(), vec![("say".to_owned(), "Second".to_owned())]);
    assert_eq!(rt.complete_command("say", "").unwrap(), Vec::new());
    assert_eq!(notes(&rt.invoke_command("say", "").unwrap()), vec!["v2 "]);
}

#[test]
fn commands_unknown_names_and_handler_errors() {
    let tmp = Tmp::new("cmd_err");
    let mut rt = tmp.runtime();
    assert!(!rt.has_command("missing"));
    assert!(
        rt.invoke_command("missing", "")
            .unwrap_err()
            .to_string()
            .contains("unknown Lua command")
    );
    assert_eq!(rt.complete_command("missing", "x").unwrap(), Vec::new());

    eval(
        &mut rt,
        r#"
        fret.command("fails", function() error("handler broke") end, {
            complete = function() error("complete broke") end,
        })
        fret.command("odd", function() end, { complete = function() return "not a table" end })
        "#,
    );
    let err = rt.invoke_command("fails", "").unwrap_err().to_string();
    assert!(
        err.contains("command 'fails' error") && err.contains("handler broke"),
        "{err}"
    );
    let err = rt.complete_command("fails", "").unwrap_err().to_string();
    assert!(
        err.contains("completion error") && err.contains("complete broke"),
        "{err}"
    );
    assert_eq!(rt.complete_command("odd", "").unwrap(), Vec::new());
}

#[test]
fn rt_run_and_rt_open_targets_and_notify_levels() {
    let tmp = Tmp::new("run_open");
    let mut rt = tmp.runtime();
    let actions = eval(
        &mut rt,
        r#"
        fret.run("tab-close")
        fret.open("https://a.test")
        fret.open("https://a.test", "window")
        fret.open("https://a.test", "private")
        fret.open("https://a.test", "tab_bg")
        fret.message("m")
        fret.notify("w", "warn")
        fret.notify("e", "error")
        fret.notify("e2", "err")
        "#,
    );
    assert_eq!(
        actions,
        vec![
            LuaAction::RunCommand("tab-close".to_owned()),
            LuaAction::OpenUrl {
                url: "https://a.test".to_owned(),
                target: OpenTarget::Current
            },
            LuaAction::OpenUrl {
                url: "https://a.test".to_owned(),
                target: OpenTarget::Window
            },
            LuaAction::OpenUrl {
                url: "https://a.test".to_owned(),
                target: OpenTarget::Private
            },
            LuaAction::OpenUrl {
                url: "https://a.test".to_owned(),
                target: OpenTarget::TabBg
            },
            LuaAction::Notify {
                text: "m".to_owned(),
                level: MessageLevel::Info
            },
            LuaAction::Notify {
                text: "w".to_owned(),
                level: MessageLevel::Warning
            },
            LuaAction::Notify {
                text: "e".to_owned(),
                level: MessageLevel::Error
            },
            LuaAction::Notify {
                text: "e2".to_owned(),
                level: MessageLevel::Error
            },
        ]
    );
    assert!(eval_err(&mut rt, r#"fret.open("x", "sideways")"#).contains("invalid open target"));
    assert!(eval_err(&mut rt, r#"fret.notify("x", "loud")"#).contains("invalid message level"));
}

// --- Events ---------------------------------------------------------------------------------------

#[test]
fn rt_on_accepts_every_fret_event_and_passes_payload() {
    let tmp = Tmp::new("all_events");
    let mut rt = tmp.runtime();
    for event in LuaEvent::ALL {
        let name = event.as_str();
        eval(
            &mut rt,
            &format!(r#"fret.on({name:?}, function(e) fret.notify({name:?} .. ":" .. tostring(e.extra)) end)"#),
        );
    }
    for event in LuaEvent::ALL {
        let (cancelled, actions) = rt.emit_event(event, fields(&[("extra", "x")]));
        assert!(!cancelled, "{} must not be cancelled", event.as_str());
        assert_eq!(notes(&actions), vec![format!("{}:x", event.as_str())]);
    }
}

#[test]
fn event_names_match_fret_list() {
    let names: Vec<&str> = LuaEvent::ALL.iter().map(|e| e.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "startup",
            "quit",
            "load_started",
            "load_finished",
            "url_changed",
            "title_changed",
            "page_error",
            "tab_opened",
            "tab_closed",
            "tab_moved",
            "tab_selected",
            "window_opened",
            "window_closed",
            "focus_gained",
            "focus_lost",
            "mode_changed",
            "insert_entered",
            "command",
            "command_before",
            "key",
            "setting_changed",
            "theme_changed",
            "prompt_shown",
            "permission_answered",
            "download_started",
            "download_finished",
            "fileselect",
        ]
    );
    for event in LuaEvent::ALL {
        assert_eq!(LuaEvent::from_name(event.as_str()), Some(event));
    }
}

#[test]
fn rt_on_rejects_unknown_event_and_bad_arguments() {
    let tmp = Tmp::new("on_bad");
    let mut rt = tmp.runtime();
    assert!(eval_err(&mut rt, r#"fret.on("no_such_event", function() end)"#).contains("unknown event"));
    assert!(eval_err(&mut rt, r#"fret.on("startup", 5)"#).contains("fret.on expects"));
    assert!(eval_err(&mut rt, r#"fret.on("startup", { once = true })"#).contains("missing callback"));
    assert!(eval_err(&mut rt, r#"fret.off(true)"#).contains("fret.off expects"));
}

#[test]
fn event_payload_fields_reach_handlers() {
    let tmp = Tmp::new("payloads");
    let mut rt = tmp.runtime();
    eval(
        &mut rt,
        r#"
        fret.on("title_changed", function(e) fret.notify(e.url .. "|" .. e.title) end)
        fret.on("tab_moved", function(e) fret.notify(e.from .. "->" .. e.to) end)
        fret.on("mode_changed", function(e) fret.notify(e.from .. "->" .. e.to) end)
        fret.on("setting_changed", function(e) fret.notify(e.name .. "=" .. e.value) end)
        fret.on("permission_answered", function(e) fret.notify(e.site .. ":" .. e.answer .. ":" .. e.remembered) end)
        fret.on("download_finished", function(e) fret.notify(e.path .. ":" .. e.state) end)
        fret.on("page_error", function(e) fret.notify(e.error) end)
        "#,
    );
    let cases = [
        (
            LuaEvent::TitleChanged,
            vec![("url", "https://a.test/"), ("title", "A")],
            "https://a.test/|A",
        ),
        (LuaEvent::TabMoved, vec![("from", "1"), ("to", "3")], "1->3"),
        (
            LuaEvent::ModeChanged,
            vec![("from", "normal"), ("to", "insert")],
            "normal->insert",
        ),
        (
            LuaEvent::SettingChanged,
            vec![("name", "zoom.default"), ("value", "110")],
            "zoom.default=110",
        ),
        (
            LuaEvent::PermissionAnswered,
            vec![("site", "a.test"), ("answer", "allow"), ("remembered", "true")],
            "a.test:allow:true",
        ),
        (
            LuaEvent::DownloadFinished,
            vec![("path", "/tmp/f"), ("state", "done")],
            "/tmp/f:done",
        ),
        (
            LuaEvent::PageError,
            vec![("error", "ERR_NAME_NOT_RESOLVED")],
            "ERR_NAME_NOT_RESOLVED",
        ),
    ];
    for (event, f, expected) in cases {
        let (_, actions) = rt.emit_event(event, fields(&f));
        assert_eq!(notes(&actions), vec![expected], "{}", event.as_str());
    }
}

#[test]
fn only_command_before_key_and_fileselect_are_cancellable() {
    let tmp = Tmp::new("cancel");
    let mut rt = tmp.runtime();
    for event in LuaEvent::ALL {
        eval(
            &mut rt,
            &format!(r#"fret.on({:?}, function() return true end)"#, event.as_str()),
        );
    }
    for event in LuaEvent::ALL {
        let (cancelled, _) = rt.emit_event(event, BTreeMap::new());
        let expected = matches!(event, LuaEvent::CommandBefore | LuaEvent::Key | LuaEvent::Fileselect);
        assert_eq!(cancelled, expected, "{}", event.as_str());
    }
}

#[test]
fn veto_stops_later_hooks_and_non_true_return_does_not_veto() {
    let tmp = Tmp::new("veto");
    let mut rt = tmp.runtime();
    eval(
        &mut rt,
        r#"
        fret.on("key", function(e) fret.notify("first " .. e.keys) return 1 end)
        fret.on("key", function(e) if e.keys == "x" then return true end end)
        fret.on("key", function() fret.notify("third") end)
        "#,
    );
    let (cancelled, actions) = rt.emit_event(LuaEvent::Key, fields(&[("keys", "x"), ("mode", "normal")]));
    assert!(cancelled);
    assert_eq!(notes(&actions), vec!["first x"]);
    let (cancelled, actions) = rt.emit_event(LuaEvent::Key, fields(&[("keys", "y")]));
    assert!(!cancelled);
    assert_eq!(notes(&actions), vec!["first y", "third"]);
}

#[test]
fn fileselect_hook_takes_the_field_and_answers_later() {
    let tmp = Tmp::new("fileselect");
    let mut rt = tmp.runtime();
    eval(
        &mut rt,
        r#"
        fret.on("fileselect", function(e)
            fret.answer_fileselect(e.id, { e.dir .. "/a.txt" })
            return true
        end)
        "#,
    );
    let (cancelled, actions) = rt.emit_event(
        LuaEvent::Fileselect,
        fields(&[
            ("id", "abc"),
            ("mode", "file"),
            ("dir", "/home/u"),
            ("extensions", "txt"),
        ]),
    );
    assert!(cancelled);
    assert_eq!(
        actions,
        vec![LuaAction::AnswerFileselect {
            id: "abc".to_owned(),
            paths: Some(vec!["/home/u/a.txt".to_owned()]),
        }]
    );
    let actions = eval(&mut rt, r#"fret.answer_fileselect("abc")"#);
    assert_eq!(
        actions,
        vec![LuaAction::AnswerFileselect {
            id: "abc".to_owned(),
            paths: None,
        }]
    );
    assert!(eval_err(&mut rt, r#"fret.answer_fileselect(true)"#).contains("answer_fileselect id"));
}

#[test]
fn failing_event_handler_does_not_block_others_or_veto() {
    let tmp = Tmp::new("handler_err");
    let mut rt = tmp.runtime();
    eval(
        &mut rt,
        r#"
        fret.on("command_before", function() error("broken hook") end)
        fret.on("command_before", function(e) fret.notify("still ran " .. e.name) end)
        "#,
    );
    let (cancelled, actions) = rt.emit_event(LuaEvent::CommandBefore, fields(&[("name", "open"), ("args", "")]));
    assert!(!cancelled);
    assert_eq!(notes(&actions), vec!["still ran open"]);
}

#[test]
fn rt_off_by_group_name_and_pattern_falls_back_to_current_url() {
    let tmp = Tmp::new("off_group");
    let mut rt = tmp.runtime();
    rt.update_snapshot(snapshot("https://docs.example.com/x"));
    eval(
        &mut rt,
        r#"
        fret.on("focus_gained", { group = "g", pattern = "*.example.com" }, function() fret.notify("g1") end)
        fret.on("focus_gained", { group = "g" }, function() fret.notify("g2") end)
        fret.on("focus_gained", { pattern = "other.test" }, function() fret.notify("other") end)
        "#,
    );
    let (_, actions) = rt.emit_event(LuaEvent::FocusGained, BTreeMap::new());
    assert_eq!(notes(&actions), vec!["g1", "g2"]);
    eval(&mut rt, r#"fret.off("g")"#);
    let (_, actions) = rt.emit_event(LuaEvent::FocusGained, BTreeMap::new());
    assert!(actions.is_empty());
}

#[test]
fn rt_on_returns_distinct_ids_and_once_hooks_fire_once() {
    let tmp = Tmp::new("once");
    let mut rt = tmp.runtime();
    eval(
        &mut rt,
        r#"
        local a = fret.on("startup", { once = true }, function() fret.notify("once") end)
        local b = fret.on("startup", function() fret.notify("always") end)
        assert(type(a) == "number" and a ~= b)
        assert(fret.group("x") == "x")
        "#,
    );
    assert_eq!(
        notes(&rt.emit_event(LuaEvent::Startup, BTreeMap::new()).1),
        vec!["once", "always"]
    );
    assert_eq!(
        notes(&rt.emit_event(LuaEvent::Startup, BTreeMap::new()).1),
        vec!["always"]
    );
}

// --- Timers ---------------------------------------------------------------------------------------

#[test]
fn deferred_timer_stopped_before_due_never_fires_and_registry_empties() {
    let tmp = Tmp::new("defer_stop");
    let mut rt = tmp.runtime();
    assert!(rt.next_timer_deadline().is_none());
    eval(
        &mut rt,
        r#"local h = fret.defer(0, function() fret.notify("no") end); h:stop()"#,
    );
    assert!(rt.next_timer_deadline().is_none());
    assert!(rt.poll_timers(Instant::now() + Duration::from_secs(1)).is_empty());
}

#[test]
fn deferred_timer_fires_once_and_negative_delay_is_immediate() {
    let tmp = Tmp::new("defer_once");
    let mut rt = tmp.runtime();
    eval(&mut rt, r#"fret.defer(-5, function() fret.notify("now") end)"#);
    let now = Instant::now() + Duration::from_millis(1);
    assert_eq!(notes(&rt.poll_timers(now)), vec!["now"]);
    assert!(rt.poll_timers(now + Duration::from_secs(1)).is_empty());
    assert!(rt.next_timer_deadline().is_none());
}

#[test]
fn every_timer_repeats_until_stopped_from_its_own_callback() {
    let tmp = Tmp::new("every_repeat");
    let mut rt = tmp.runtime();
    eval(
        &mut rt,
        r#"
        local n = 0
        local h
        h = fret.every(10, function()
            n = n + 1
            fret.notify("tick " .. n)
            if n == 2 then h:stop() end
        end)
        "#,
    );
    let start = Instant::now();
    assert!(rt.poll_timers(start).is_empty());
    assert_eq!(
        notes(&rt.poll_timers(start + Duration::from_millis(20))),
        vec!["tick 1"]
    );
    assert_eq!(
        notes(&rt.poll_timers(start + Duration::from_millis(40))),
        vec!["tick 2"]
    );
    assert!(rt.poll_timers(start + Duration::from_millis(80)).is_empty());
    assert!(rt.next_timer_deadline().is_none());
}

#[test]
fn failing_timer_callback_does_not_block_other_timers() {
    let tmp = Tmp::new("timer_err");
    let mut rt = tmp.runtime();
    eval(
        &mut rt,
        r#"
        fret.defer(0, function() error("timer broke") end)
        fret.defer(0, function() fret.notify("second") end)
        "#,
    );
    assert_eq!(
        notes(&rt.poll_timers(Instant::now() + Duration::from_millis(5))),
        vec!["second"]
    );
}

#[test]
fn float_timeout_closes_float_and_runs_on_close() {
    let tmp = Tmp::new("float_timeout");
    let mut rt = tmp.runtime();
    let actions = eval(
        &mut rt,
        r#"FLOAT = fret.ui.float({ title = "t", timeout = 30, on_close = function() fret.notify("closed") end })"#,
    );
    let id = match &actions[..] {
        [LuaAction::UiFloatOpen(f)] => f.id,
        other => panic!("unexpected {other:?}"),
    };
    assert!(rt.poll_timers(Instant::now()).is_empty());
    let fired = rt.poll_timers(Instant::now() + Duration::from_millis(60));
    assert!(fired.contains(&LuaAction::UiFloatClose(id)));
    assert_eq!(notes(&fired), vec!["closed"]);
    eval(&mut rt, "assert(FLOAT:is_open() == false)");
}

// --- Stores ---------------------------------------------------------------------------------------

#[test]
fn store_requires_valid_name_in_config_lua() {
    let tmp = Tmp::new("store_name");
    let mut rt = tmp.runtime();
    assert!(eval_err(&mut rt, "fret.store()").contains("name is required"));
    assert!(eval_err(&mut rt, r#"fret.store("../escape")"#).contains("invalid store name"));
    assert!(eval_err(&mut rt, r#"fret.store("a b")"#).contains("invalid store name"));
}

#[test]
fn store_set_nil_removes_and_nested_values_round_trip_on_disk() {
    let tmp = Tmp::new("store_disk");
    let mut rt = tmp.runtime();
    eval(
        &mut rt,
        r#"
        local s = fret.store("notes")
        s.set("list", { 1, "two", { deep = true } })
        s.set("gone", "x")
        s.set("gone", nil)
        assert(s.get("gone") == nil)
        local all = s.all()
        assert(all.gone == nil and all.list[3].deep == true)
        "#,
    );
    let path = tmp.data_dir().join("stores/notes.json");
    let json: serde_json::Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(json, serde_json::json!({ "list": [1, "two", { "deep": true }] }));
    assert!(eval_err(&mut rt, r#"fret.store("notes").get(5)"#).contains("expected string key"));
    assert!(eval_err(&mut rt, r#"fret.store("notes").set(5, 1)"#).contains("expected string key"));
}

#[test]
fn plugin_store_defaults_to_data_and_is_kept_under_the_plugin() {
    let tmp = Tmp::new("store_plugin");
    let mut rt = tmp.runtime();
    let dir = tmp.plugin(
        "storer",
        None,
        &[(
            "plugin/init.lua",
            r#"fret.store().set("k", "v"); fret.store("extra").set("k", 1)"#,
        )],
    );
    add_and_load(&mut rt, &dir, "storer").unwrap();
    let base = tmp.data_dir().join("stores/plugins/storer");
    assert!(base.join("data.json").is_file());
    assert!(base.join("extra.json").is_file());
    eval(&mut rt, r#"assert(fret.store("data").get("k") == nil)"#);
}

#[test]
fn rt_json_encode_rejects_functions_and_decode_rejects_bad_text() {
    let tmp = Tmp::new("json_err");
    let mut rt = tmp.runtime();
    assert!(eval_err(&mut rt, "fret.json.encode({ f = function() end })").contains("cannot encode"));
    assert!(!eval_err(&mut rt, r#"fret.json.decode("{nope")"#).is_empty());
    eval(
        &mut rt,
        r#"assert(fret.json.encode(true) == "true"); assert(fret.json.decode("null") == nil)"#,
    );
}

// --- Statusbar widgets ----------------------------------------------------------------------------

#[test]
fn statusbar_widget_value_conversions() {
    let tmp = Tmp::new("widget_values");
    let mut rt = tmp.runtime();
    eval(
        &mut rt,
        r#"
        fret.statusbar.widget("int", function() return 7 end)
        fret.statusbar.widget("float", function() return 1.5 end)
        fret.statusbar.widget("bool", function() return true end)
        fret.statusbar.widget("nil", function() return nil end)
        fret.statusbar.widget("table", function() return {} end)
        fret.statusbar.widget("empty", function() return "" end)
        "#,
    );
    assert_eq!(rt.eval_statusbar_widget("int").as_deref(), Some("7"));
    assert_eq!(rt.eval_statusbar_widget("float").as_deref(), Some("1.5"));
    assert_eq!(rt.eval_statusbar_widget("bool").as_deref(), Some("true"));
    assert_eq!(rt.eval_statusbar_widget("nil"), None);
    assert_eq!(rt.eval_statusbar_widget("table"), None);
    assert_eq!(rt.eval_statusbar_widget("empty").as_deref(), Some(""));
    assert!(rt.has_statusbar_widget("nil") && rt.has_statusbar_widget("table"));
    assert_eq!(rt.eval_statusbar_widget("unknown"), None);
}

#[test]
fn statusbar_widget_replace_remove_and_name_validation() {
    let tmp = Tmp::new("widget_replace");
    let mut rt = tmp.runtime();
    eval(
        &mut rt,
        r#"
        fret.statusbar.widget("w", function() return "a" end)
        fret.statusbar.widget("w", function() return "b" end)
        "#,
    );
    assert_eq!(rt.eval_statusbar_widget("w").as_deref(), Some("b"));
    eval(&mut rt, r#"fret.statusbar.widget("w", nil)"#);
    assert!(!rt.has_statusbar_widget("w"));
    assert!(eval_err(&mut rt, r#"fret.statusbar.widget("bad name", function() end)"#).contains("invalid widget name"));
}

#[test]
fn statusbar_widget_timeout_is_about_50ms_and_spares_fast_widgets() {
    let tmp = Tmp::new("widget_timeout");
    let mut rt = tmp.runtime();
    eval(
        &mut rt,
        r#"
        fret.statusbar.widget("slow", function() local t = os.clock() while os.clock() - t < 0.02 do end return "ok" end)
        fret.statusbar.widget("spin", function() while true do end end)
        "#,
    );
    assert_eq!(rt.eval_statusbar_widget("slow").as_deref(), Some("ok"));
    let start = Instant::now();
    assert_eq!(rt.eval_statusbar_widget("spin"), None);
    assert!(start.elapsed() >= Duration::from_millis(50));
    assert!(!rt.has_statusbar_widget("spin"));
    // The timeout hook must not stay installed after the widget returns.
    eval(&mut rt, "local t = os.clock() while os.clock() - t < 0.08 do end");
}

#[test]
fn statusbar_widget_side_effects_are_ignored() {
    let tmp = Tmp::new("widget_effects");
    let mut rt = tmp.runtime();
    eval(
        &mut rt,
        r#"fret.statusbar.widget("noisy", function() fret.notify("ignored") return "x" end)"#,
    );
    assert_eq!(rt.eval_statusbar_widget("noisy").as_deref(), Some("x"));
    assert!(rt.drain_actions().is_empty());
}

// --- Processes ------------------------------------------------------------------------------------

#[test]
fn spawn_reports_exit_code_stderr_cwd_and_env() {
    let tmp = Tmp::new("spawn_opts");
    let mut rt = tmp.runtime();
    eval(
        &mut rt,
        &format!(
            r#"
            fret.spawn("sh -c 'exit 3'", function(r) fret.notify("code " .. tostring(r.code)) end)
            fret.spawn({{ "sh", "-c", "printf err >&2" }}, function(r) fret.notify("stderr " .. r.stderr) end)
            fret.spawn({{ "pwd" }}, {{ cwd = {} }}, function(r) fret.notify("cwd " .. r.stdout:gsub("%s+$", "")) end)
            fret.spawn({{ "sh", "-c", "printf %s \"$RT_FOO\"" }}, {{ env = {{ RT_FOO = "bar" }} }}, function(r)
                fret.notify("env " .. r.stdout)
            end)
            "#,
            lua_path(&tmp.path)
        ),
    );
    assert_eq!(rt.pending_async_count(), 4);
    let mut got = notes(&poll_async_until(&mut rt, 4));
    got.sort();
    let mut want = vec![
        "code 3".to_owned(),
        "stderr err".to_owned(),
        format!("cwd {}", tmp.path.canonicalize().unwrap().display()),
        "env bar".to_owned(),
    ];
    want.sort();
    assert_eq!(got, want);
    assert_eq!(rt.pending_async_count(), 0);
}

#[test]
fn spawn_missing_program_sets_error_and_nil_code() {
    let tmp = Tmp::new("spawn_missing");
    let mut rt = tmp.runtime();
    eval(
        &mut rt,
        r#"
        fret.spawn({ "fret-definitely-not-a-program" }, function(r)
            assert(r.code == nil and r.error ~= nil)
            fret.notify("failed")
        end)
        fret.spawn({}, function(r) assert(r.error ~= nil) fret.notify("empty") end)
        assert(fret.which("fret-definitely-not-a-program") == nil)
        "#,
    );
    let mut got = notes(&poll_async_until(&mut rt, 2));
    got.sort();
    assert_eq!(got, vec!["empty", "failed"]);
    assert!(eval_err(&mut rt, "fret.spawn(5)").contains("fret.spawn argv"));
    assert!(eval_err(&mut rt, r#"fret.spawn("x", 5)"#).contains("fret.spawn opts"));
    assert!(eval_err(&mut rt, r#"fret.spawn("echo 'open")"#).contains("unterminated quote"));
}

#[test]
fn split_command_line_handles_quotes_and_escapes() {
    assert_eq!(
        split_command_line(r#"a 'b c' "d \"e\"" f\ g ''"#).unwrap(),
        vec!["a", "b c", "d \"e\"", "f g", ""]
    );
    assert_eq!(split_command_line("   ").unwrap(), Vec::<String>::new());
    assert!(split_command_line("trail\\").is_err());
    assert!(split_command_line("\"open").is_err());
}

// --- fret.ui.* --------------------------------------------------------------------------------------

fn float_of(actions: &[LuaAction]) -> crate::contract::FloatOverlay {
    actions
        .iter()
        .find_map(|a| match a {
            LuaAction::UiFloatOpen(f) => Some(f.clone()),
            _ => None,
        })
        .expect("float open action")
}

fn panel_of(actions: &[LuaAction]) -> crate::contract::PanelOverlay {
    actions
        .iter()
        .find_map(|a| match a {
            LuaAction::UiPanelOpen(p) => Some(p.clone()),
            _ => None,
        })
        .expect("panel open action")
}

#[test]
fn float_defaults_width_clamp_and_positions() {
    let tmp = Tmp::new("float_defaults");
    let mut rt = tmp.runtime();
    let f = float_of(&eval(&mut rt, r#"fret.ui.float({ lines = "one line" })"#));
    assert_eq!(
        (f.width_chars, f.position, f.title.clone()),
        (60, FloatPosition::Center, None)
    );
    assert_eq!(f.lines.len(), 1);
    assert_eq!(float_of(&eval(&mut rt, "fret.ui.float({ width = 1 })")).width_chars, 10);
    assert_eq!(
        float_of(&eval(&mut rt, "fret.ui.float({ width = 999 })")).width_chars,
        200
    );
    for (name, pos) in [
        ("center", FloatPosition::Center),
        ("top", FloatPosition::Top),
        ("bottom", FloatPosition::Bottom),
        ("top-right", FloatPosition::TopRight),
        ("bottom-right", FloatPosition::BottomRight),
    ] {
        let f = float_of(&eval(&mut rt, &format!("fret.ui.float({{ position = {name:?} }})")));
        assert_eq!(f.position, pos, "{name}");
    }
    assert!(eval_err(&mut rt, r#"fret.ui.float({ position = "left" })"#).contains("invalid float position"));
    assert!(eval_err(&mut rt, "fret.ui.float({ lines = 5 })").contains("lines must be"));
    assert!(eval_err(&mut rt, "fret.ui.float({ lines = { 5 } })").contains("line entry"));
}

#[test]
fn float_handle_update_close_and_double_close() {
    let tmp = Tmp::new("float_handle");
    let mut rt = tmp.runtime();
    let actions = eval(
        &mut rt,
        r#"F = fret.ui.float({ title = "a", keys = { q = function(f) f:close() end } })"#,
    );
    let id = float_of(&actions).id;
    let updated = eval(
        &mut rt,
        r#"F:update({ lines = { "x", "y" }, width = 30 }); assert(F.id > 0)"#,
    );
    match &updated[..] {
        [LuaAction::UiFloatUpdate(f)] => {
            assert_eq!(
                (f.id, f.lines.len(), f.width_chars, f.title.as_deref()),
                (id, 2, 30, Some("a"))
            );
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(!rt.float_has_key(id, "z"));
    assert_eq!(rt.invoke_float_key(id, "q").unwrap(), vec![LuaAction::UiFloatClose(id)]);
    assert!(!rt.float_has_key(id, "q"));
    assert!(rt.close_float(id).unwrap().is_empty());
    assert!(rt.invoke_float_key(id, "q").unwrap().is_empty());
    assert!(rt.close_float(424_242).unwrap().is_empty());
    eval(&mut rt, "assert(F:is_open() == false)");
}

#[test]
fn panel_defaults_sides_update_and_focus() {
    let tmp = Tmp::new("panel");
    let mut rt = tmp.runtime();
    let p = panel_of(&eval(&mut rt, "P = fret.ui.panel({})"));
    assert_eq!((p.side, p.size_px), (PanelSide::Left, 300.0));
    let p = panel_of(&eval(&mut rt, r#"fret.ui.panel({ side = "bottom" })"#));
    assert_eq!((p.side, p.size_px), (PanelSide::Bottom, 200.0));
    let p = panel_of(&eval(&mut rt, r#"fret.ui.panel({ side = "right", size = 1 })"#));
    assert_eq!((p.side, p.size_px), (PanelSide::Right, 40.0));
    assert!(eval_err(&mut rt, r#"fret.ui.panel({ side = "top" })"#).contains("invalid panel side"));

    let actions = eval(&mut rt, r#"P:update({ title = "T" }); P:focus(); assert(P:is_open())"#);
    assert!(matches!(&actions[0], LuaAction::UiPanelUpdate(p) if p.title.as_deref() == Some("T")));
    assert!(matches!(actions[1], LuaAction::UiPanelFocus(_)));
    let actions = eval(&mut rt, "P:close(); assert(P:is_open() == false)");
    assert!(matches!(actions[..], [LuaAction::UiPanelClose(_)]));
}

#[test]
fn panel_key_and_on_close_errors_are_reported() {
    let tmp = Tmp::new("panel_err");
    let mut rt = tmp.runtime();
    let actions = eval(
        &mut rt,
        r#"fret.ui.panel({ keys = { x = function() error("key broke") end }, on_close = function() error("close broke") end })"#,
    );
    let id = panel_of(&actions).id;
    let err = rt.invoke_panel_key(id, "x", 0).unwrap_err().to_string();
    assert!(err.contains("key 'x' error") && err.contains("key broke"), "{err}");
    assert!(rt.invoke_panel_key(id, "missing", 0).unwrap().is_empty());
    let err = rt.close_panel(id).unwrap_err().to_string();
    assert!(err.contains("on_close error") && err.contains("close broke"), "{err}");
    assert!(!rt.panel_has_key(id, "x"));
}

#[test]
fn page_defaults_handle_methods_and_move_events() {
    let tmp = Tmp::new("page");
    let mut rt = tmp.runtime();
    let actions = eval(
        &mut rt,
        r#"PG = fret.ui.page({ on_move = function(x, y, page) fret.notify("moved " .. x .. "," .. y) end })"#,
    );
    let id = match &actions[..] {
        [
            LuaAction::UiPageOpen {
                id,
                plugin,
                path,
                where_at,
                size_px,
                ..
            },
        ] => {
            assert_eq!(
                (plugin.as_str(), path.as_str(), where_at.as_str(), *size_px),
                ("config", "index.html", "tab", 400.0)
            );
            *id
        }
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(
        notes(&rt.deliver_page_move(id, 3.0, 4.0).unwrap()),
        vec!["moved 3.0,4.0"]
    );
    assert!(rt.deliver_page_message(id, "x", "{}").unwrap().is_empty());
    assert!(rt.deliver_page_message(9_999, "x", "{}").unwrap().is_empty());
    let actions = eval(&mut rt, r#"PG:send("hello", { n = 1 }); PG:resize(10, 20); PG:close()"#);
    assert_eq!(
        actions,
        vec![
            LuaAction::UiPageSend {
                id,
                name: "hello".to_owned(),
                data_json: r#"{"n":1}"#.to_owned(),
            },
            LuaAction::UiPageResize {
                id,
                width: 10,
                height: 20,
            },
            LuaAction::UiPageClose(id),
        ]
    );
}

#[test]
fn ui_css_empty_or_nil_removes_stylesheet() {
    let tmp = Tmp::new("css");
    let mut rt = tmp.runtime();
    let actions = eval(&mut rt, r#"fret.ui.css("a{}"); fret.ui.css(""); fret.ui.css()"#);
    let css: Vec<Option<String>> = actions
        .into_iter()
        .map(|a| match a {
            LuaAction::UiCss { plugin, css } => {
                assert_eq!(plugin, "config");
                css
            }
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    assert_eq!(css, vec![Some("a{}".to_owned()), None, None]);
}

#[test]
fn ui_select_format_cancel_and_two_argument_form() {
    let tmp = Tmp::new("select");
    let mut rt = tmp.runtime();
    let actions = eval(
        &mut rt,
        r#"
        fret.ui.select({ { n = "a" }, { n = "b" } }, { prompt = "P", format = function(i) return "<" .. i.n .. ">" end },
            function(item, idx) fret.notify(item == nil and "cancelled" or item.n .. idx) end)
        fret.ui.select({ 1, 2 }, function(item, idx) fret.notify("plain " .. tostring(item)) end)
        "#,
    );
    let ids: Vec<u64> = actions
        .iter()
        .map(|a| match a {
            LuaAction::UiSelect { id, .. } => *id,
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    assert!(
        matches!(&actions[0], LuaAction::UiSelect { prompt, items, .. } if prompt == "P" && items == &["<a>", "<b>"])
    );
    assert!(
        matches!(&actions[1], LuaAction::UiSelect { prompt, items, .. } if prompt.is_empty() && items == &["1", "2"])
    );
    assert_eq!(notes(&rt.resolve_ui_select(ids[0], None).unwrap()), vec!["cancelled"]);
    assert!(rt.resolve_ui_select(ids[0], Some(0)).unwrap().is_empty());
    assert_eq!(notes(&rt.resolve_ui_select(ids[1], Some(0)).unwrap()), vec!["plain 1"]);
    assert!(eval_err(&mut rt, "fret.ui.select({ 1 })").contains("missing on_choice"));
    assert!(eval_err(&mut rt, "fret.ui.select({ 1 }, 5, function() end)").contains("opts must be"));
}

#[test]
fn ui_input_cancel_defaults_and_callback_error() {
    let tmp = Tmp::new("input");
    let mut rt = tmp.runtime();
    let actions = eval(
        &mut rt,
        r#"
        fret.ui.input(function(text) fret.notify(text == nil and "none" or text) end)
        fret.ui.input({}, function() error("input broke") end)
        "#,
    );
    let (a, b) = match &actions[..] {
        [
            LuaAction::UiInput {
                id: a,
                prompt,
                default,
                secret,
            },
            LuaAction::UiInput { id: b, .. },
        ] => {
            assert!(prompt.is_empty() && default.is_empty() && !secret);
            (*a, *b)
        }
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(notes(&rt.resolve_ui_input(a, None).unwrap()), vec!["none"]);
    let err = rt.resolve_ui_input(b, Some("x".to_owned())).unwrap_err().to_string();
    assert!(
        err.contains("fret.ui.input callback error") && err.contains("input broke"),
        "{err}"
    );
    assert!(rt.resolve_ui_input(b, None).unwrap().is_empty());
    assert!(eval_err(&mut rt, "fret.ui.input({})").contains("missing on_confirm"));
}

#[test]
fn ui_pick_files_options_and_cancel() {
    let tmp = Tmp::new("pick");
    let mut rt = tmp.runtime();
    let actions = eval(
        &mut rt,
        r#"fret.ui.pick_files({ prompt = "Open", dir = "/srv", folder = true, extensions = { "pdf", "txt" } },
            function(paths) fret.notify(paths == nil and "cancel" or #paths) end)"#,
    );
    let id = match &actions[..] {
        [
            LuaAction::UiPickFiles {
                id,
                prompt,
                dir,
                multiple,
                folder,
                extensions,
            },
        ] => {
            assert_eq!(prompt, "Open");
            assert_eq!(dir.as_deref(), Some("/srv"));
            assert!(!multiple && *folder);
            assert_eq!(extensions, &["pdf", "txt"]);
            *id
        }
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(notes(&rt.resolve_ui_pick_files(id, None).unwrap()), vec!["cancel"]);
    assert!(eval_err(&mut rt, "fret.ui.pick_files()").contains("missing on_choice"));
}

// --- fret.page.* ------------------------------------------------------------------------------------

#[test]
fn page_actions_emit_host_requests() {
    let tmp = Tmp::new("page_actions");
    let mut rt = tmp.runtime();
    rt.update_snapshot(snapshot("https://login.example.com/"));
    let actions = eval(
        &mut rt,
        r#"
        fret.page.fill_login({ host = "login.example.com", username = "u" })
        fret.page.eval("1 + 1", function() end, { frame = "all" })
        fret.page.eval("2", function() end)
        fret.page.hint({ selector = "img", action = function() end })
        "#,
    );
    assert_eq!(
        actions[0],
        LuaAction::PageFillLogin {
            host: "login.example.com".to_owned(),
            username: Some("u".to_owned()),
            password: None,
            submit: false,
        }
    );
    assert!(
        matches!(&actions[1], LuaAction::PageEval { code, frame, .. } if code == "1 + 1" && frame.as_deref() == Some("all"))
    );
    assert!(matches!(&actions[2], LuaAction::PageEval { frame: None, .. }));
    assert!(matches!(&actions[3], LuaAction::PageHint { selector, .. } if selector == "img"));
}

#[test]
fn page_callbacks_receive_errors_and_unknown_requests_are_ignored() {
    let tmp = Tmp::new("page_errs");
    let mut rt = tmp.runtime();
    let actions = eval(
        &mut rt,
        r#"
        fret.page.eval("x", function(v, err) fret.notify("eval " .. tostring(v) .. " " .. err) end)
        fret.page.selection(function(text, err) fret.notify("sel " .. tostring(text) .. " " .. err) end)
        fret.page.hint({ selector = "a", action = function(el, err) fret.notify("hint " .. tostring(el) .. " " .. err) end })
        "#,
    );
    let id = |i: usize| match &actions[i] {
        LuaAction::PageEval { request_id, .. }
        | LuaAction::PageSelection { request_id }
        | LuaAction::PageHint { request_id, .. } => *request_id,
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(
        notes(&rt.resolve_page_eval(id(0), None, Some("boom"), None).unwrap()),
        vec!["eval nil boom"]
    );
    assert_eq!(
        notes(&rt.resolve_page_selection(id(1), None, Some("none")).unwrap()),
        vec!["sel nil none"]
    );
    assert_eq!(
        notes(&rt.resolve_page_hint(id(2), None, None, Some("cancelled")).unwrap()),
        vec!["hint nil cancelled"]
    );
    assert!(rt.resolve_page_eval(id(0), Some("1"), None, None).unwrap().is_empty());
    assert!(rt.resolve_page_selection(id(1), Some("x"), None).unwrap().is_empty());
    assert!(rt.resolve_page_hint(id(2), None, Some("x"), None).unwrap().is_empty());
    assert!(
        rt.resolve_page_eval(7, Some("not json"), None, None)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn host_data_callbacks_receive_errors() {
    let tmp = Tmp::new("host_errs");
    let mut rt = tmp.runtime();
    let actions = eval(
        &mut rt,
        r#"
        fret.history("q", function(e, err) fret.notify("h " .. tostring(e) .. " " .. err) end)
        fret.set_bookmarks({}, function(ok, err) fret.notify("b " .. tostring(ok) .. " " .. err) end)
        fret.set_quickmarks({ { name = "g", url = "https://g.test" } })
        "#,
    );
    let hist = match &actions[0] {
        LuaAction::QueryHistory { request_id, pattern } => {
            assert_eq!(pattern, "q");
            *request_id
        }
        other => panic!("unexpected {other:?}"),
    };
    let set = match &actions[1] {
        LuaAction::SetBookmarks { request_id, items } => {
            assert!(items.is_empty());
            request_id.unwrap()
        }
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(
        actions[2],
        LuaAction::SetQuickmarks {
            request_id: None,
            items: vec![("g".to_owned(), "https://g.test".to_owned())],
        }
    );
    assert_eq!(
        notes(&rt.resolve_history(hist, None, Some("db")).unwrap()),
        vec!["h nil db"]
    );
    assert_eq!(
        notes(&rt.resolve_set_marks(set, false, Some("disk")).unwrap()),
        vec!["b nil disk"]
    );
}

#[test]
fn enter_mode_count_and_empty_snapshot_defaults() {
    let tmp = Tmp::new("enter_mode");
    let mut rt = tmp.runtime();
    let actions = eval(
        &mut rt,
        r#"
        assert(fret.count() == nil)
        assert(#fret.tabs() == 0)
        fret.enter_mode("passthrough")
        "#,
    );
    assert_eq!(
        actions,
        vec![LuaAction::EnterMode {
            mode: Mode::Passthrough,
            frame: None,
        }]
    );
    assert!(eval_err(&mut rt, r#"fret.enter_mode("flying")"#).contains("unknown mode"));
}

// --- Permission sandbox ---------------------------------------------------------------------------

const PROBE_LUA: &str = r#"
local function try(label, f)
    local ok, err = pcall(f)
    fret.notify(label .. "=" .. (ok and "ok" or tostring(err)))
end
try("spawn", function() fret.spawn({ "true" }) end)
try("which", function() fret.which("sh") end)
try("files", function() fret.answer_fileselect("1", {}) end)
try("set", function() fret.set("a.b", 1) end)
try("get", function() fret.get("a.b") end)
try("c_write", function() c.a.b = 1 end)
try("c_read", function() local _ = c.a.b end)
try("history", function() fret.history("x", function() end) end)
try("bookmarks", function() fret.bookmarks(function() end) end)
try("quickmarks", function() fret.quickmarks(function() end) end)
try("set_bookmarks", function() fret.set_bookmarks({}) end)
try("set_quickmarks", function() fret.set_quickmarks({}) end)
try("ui_css", function() fret.ui.css("a{}") end)
try("page_type", function() fret.page.type("x") end)
try("page_key", function() fret.page.key("x") end)
try("page_css", function() fret.page.css("x") end)
try("page_eval", function() fret.page.eval("1", function() end) end)
try("page_selection", function() fret.page.selection(function() end) end)
try("page_hint", function() fret.page.hint({ selector = "a", action = function() end }) end)
try("page_login", function() fret.page.fill_login({ host = "a.test" }) end)
try("passthrough", function() fret.enter_mode("passthrough") end)
try("secret", function() fret.secret.get("token", function() end) end)
"#;

const ALLOWED_WITHOUT_GRANT_LUA: &str = r#"
fret.on("url_changed", function() end)
fret.bind("x", function() end)
fret.command("probe-cmd", function() end)
fret.defer(1000, function() end)
fret.store().set("k", "v")
fret.ui.float({ title = "f" }):close()
fret.ui.panel({ title = "p" }):close()
fret.ui.select({ "a" }, function() end)
fret.ui.input({}, function() end)
fret.ui.pick_files({}, function() end)
fret.open("https://a.test", "tab")
fret.enter_mode("insert")
fret.notify("allowed")
"#;

fn probe_results(actions: &[LuaAction]) -> BTreeMap<String, String> {
    notes(actions)
        .into_iter()
        .filter_map(|n| n.split_once('=').map(|(k, v)| (k.to_owned(), v.to_owned())))
        .collect()
}

#[test]
fn unapproved_plugin_is_denied_every_gated_api() {
    let tmp = Tmp::new("deny_all");
    let mut rt = tmp.runtime();
    rt.update_snapshot(snapshot("https://a.test/"));
    let dir = tmp.plugin("probe", None, &[("plugin/init.lua", PROBE_LUA)]);
    let results = probe_results(&add_and_load(&mut rt, &dir, "probe").unwrap());
    let expected_kind = [
        ("spawn", "spawn"),
        ("which", "spawn"),
        ("files", "files"),
        ("set", "settings"),
        ("get", "settings"),
        ("c_write", "settings"),
        ("c_read", "settings"),
        ("history", "history"),
        ("bookmarks", "history"),
        ("quickmarks", "history"),
        ("set_bookmarks", "marks"),
        ("set_quickmarks", "marks"),
        ("ui_css", "ui"),
        ("page_type", "pages"),
        ("page_key", "pages"),
        ("page_css", "pages"),
        ("page_eval", "pages"),
        ("page_selection", "pages"),
        ("page_hint", "pages"),
        ("page_login", "pages"),
        ("passthrough", "keys"),
        ("secret", "secrets"),
    ];
    assert_eq!(results.len(), expected_kind.len(), "{results:?}");
    for (label, kind) in expected_kind {
        let got = &results[label];
        assert!(got.contains(&format!("lacks '{kind}' permission")), "{label}: {got}");
    }
}

#[test]
fn plugin_without_grants_can_use_unprivileged_api() {
    let tmp = Tmp::new("allowed");
    let mut rt = tmp.runtime();
    let dir = tmp.plugin("free", None, &[("plugin/init.lua", ALLOWED_WITHOUT_GRANT_LUA)]);
    let actions = add_and_load(&mut rt, &dir, "free").unwrap();
    assert_eq!(notes(&actions), vec!["allowed"]);
    assert!(rt.has_command("probe-cmd"));
}

const ALL_PERMISSIONS_MANIFEST: &str = r#"
name = "probe"
[permissions]
ui = true
spawn = true
pages = ["a.test"]
keys = true
history = true
marks = true
files = true
settings = true
secrets = true
"#;

#[test]
fn approved_plugin_gets_every_requested_permission() {
    let tmp = Tmp::new("grant_all");
    let mut rt = tmp.runtime();
    rt.update_snapshot(snapshot("https://a.test/"));
    let dir = tmp.plugin(
        "probe",
        Some(ALL_PERMISSIONS_MANIFEST),
        &[("plugin/init.lua", PROBE_LUA)],
    );
    eval(&mut rt, &format!("fret.pack.add({{ dir = {} }})", lua_path(&dir)));
    rt.approve_requested_permissions("probe").unwrap();
    let results = probe_results(&rt.load_eager_plugins().unwrap());
    for (label, got) in &results {
        assert_eq!(got, "ok", "{label}");
    }
    let info = &rt.list_plugins()[0];
    assert_eq!(info.approved_permissions, info.requested_permissions);
    assert_eq!(info.status, PluginStatus::Loaded);
}

#[test]
fn approval_without_request_or_request_without_approval_is_denied() {
    let tmp = Tmp::new("grant_mismatch");
    let mut rt = tmp.runtime();
    let dir = tmp.plugin(
        "half",
        Some("name = \"half\"\n[permissions]\nspawn = true\n"),
        &[(
            "plugin/init.lua",
            r#"fret.notify(tostring(pcall(fret.which, "sh"))); fret.notify(tostring(pcall(fret.ui.css, "")))"#,
        )],
    );
    eval(&mut rt, &format!("fret.pack.add({{ dir = {} }})", lua_path(&dir)));
    // Granting `ui` that the manifest never requested must not enable it.
    rt.approve_plugin_permissions(
        "half",
        PluginPermissions {
            ui: true,
            ..PluginPermissions::default()
        },
    )
    .unwrap();
    assert_eq!(notes(&rt.load_eager_plugins().unwrap()), vec!["false", "false"]);
    assert!(rt.approve_requested_permissions("nope").is_err());
}

#[test]
fn page_permission_matches_host_pattern_and_never_internal_pages() {
    let tmp = Tmp::new("pages_perm");
    let mut rt = tmp.runtime();
    let dir = tmp.plugin(
        "pg",
        Some("name = \"pg\"\n[permissions]\npages = [\"*.example.com\", \"*\"]\n"),
        &[(
            "plugin/init.lua",
            r#"fret.command("probe-page", function() fret.notify(tostring((pcall(fret.page.type, "x")))) end)"#,
        )],
    );
    eval(&mut rt, &format!("fret.pack.add({{ dir = {} }})", lua_path(&dir)));
    rt.approve_plugin_permissions(
        "pg",
        PluginPermissions {
            pages: vec!["*.example.com".to_owned()],
            ..PluginPermissions::default()
        },
    )
    .unwrap();
    rt.load_eager_plugins().unwrap();
    for (url, allowed) in [
        ("https://docs.example.com/", "true"),
        ("https://example.org/", "false"),
        ("about:blank", "false"),
        ("fret://settings", "false"),
        ("fret://newtab", "false"),
    ] {
        rt.update_snapshot(snapshot(url));
        let actions = rt.invoke_command("probe-page", "").unwrap();
        assert_eq!(notes(&actions), vec![allowed], "{url}");
    }
}

#[test]
fn approvals_persist_across_runtimes_and_revoke_removes_them() {
    let tmp = Tmp::new("persist");
    let dir = tmp.plugin(
        "keeper",
        Some("name = \"keeper\"\n[permissions]\nui = true\n"),
        &[("plugin/init.lua", r#"fret.ui.css("a{}")"#)],
    );
    let add = format!("fret.pack.add({{ dir = {} }})", lua_path(&dir));
    {
        let mut rt = tmp.runtime();
        eval(&mut rt, &add);
        rt.approve_requested_permissions("keeper").unwrap();
    }
    assert!(tmp.data_dir().join("plugin-permissions.json").is_file());
    let mut rt = tmp.runtime();
    eval(&mut rt, &add);
    assert!(rt.load_eager_plugins().is_ok());
    rt.revoke_plugin_permissions("keeper").unwrap();
    let mut rt = tmp.runtime();
    eval(&mut rt, &add);
    assert!(
        rt.load_eager_plugins()
            .unwrap_err()
            .to_string()
            .contains("lacks 'ui' permission")
    );
}

#[test]
fn sandbox_removes_unsafe_globals_and_keeps_safe_ones() {
    let tmp = Tmp::new("sandbox_env");
    let mut rt = tmp.runtime();
    let dir = tmp.plugin(
        "env",
        None,
        &[(
            "plugin/init.lua",
            r#"
            for _, name in ipairs({ "io", "debug", "package", "dofile", "loadfile", "collectgarbage", "loadstring" }) do
                assert(_G[name] == nil, name)
            end
            assert(os.execute == nil and os.remove == nil and os.getenv == nil and os.exit == nil)
            assert(type(os.time()) == "number" and type(os.clock()) == "number")
            assert(string.dump == nil and string.format("%d", 3) == "3")
            assert(math.floor(1.5) == 1 and table.concat({ "a", "b" }) == "ab" and utf8.char(65) == "A")
            assert(_G == _ENV and _G.rt == rt and c ~= nil)
            GLOBAL_FROM_PLUGIN = true
            fret.notify("sandboxed")
            "#,
        )],
    );
    assert_eq!(notes(&add_and_load(&mut rt, &dir, "env").unwrap()), vec!["sandboxed"]);
    // Plugin globals stay inside the plugin environment.
    eval(&mut rt, "assert(GLOBAL_FROM_PLUGIN == nil)");
}

#[test]
fn sandbox_load_is_text_only_and_defaults_to_plugin_env() {
    let tmp = Tmp::new("sandbox_load");
    let mut rt = tmp.runtime();
    let dir = tmp.plugin(
        "loader",
        None,
        &[(
            "plugin/init.lua",
            r#"
            SECRET = "inside"
            local f = assert(load("return SECRET"))
            assert(f() == "inside")
            local g = assert(load("return SECRET", "chunk", "t", {}))
            assert(g() == nil)
            assert(not pcall(load, "\27Lua binary"))
            assert(not pcall(load, "return 1", "c", "b"))
            local bad, err = load("return +")
            assert(bad == nil and type(err) == "string")
            fret.notify("load ok")
            "#,
        )],
    );
    assert_eq!(notes(&add_and_load(&mut rt, &dir, "loader").unwrap()), vec!["load ok"]);
}

#[test]
fn require_finds_only_own_modules_and_declared_dependencies() {
    let tmp = Tmp::new("require_scope");
    let mut rt = tmp.runtime();
    let lib = tmp.plugin(
        "lib",
        Some("name = \"lib\"\n"),
        &[("lua/lib/util.lua", "return { v = 1 }")],
    );
    let other = tmp.plugin(
        "other",
        Some("name = \"other\"\n"),
        &[("lua/secretmod.lua", "return { v = 2 }")],
    );
    let app = tmp.plugin(
        "app",
        Some("name = \"app\"\ndependencies = [\"lib\"]\n"),
        &[
            ("lua/app/inner.lua", "COUNT = (COUNT or 0) + 1; return { n = COUNT }"),
            (
                "plugin/init.lua",
                r#"
                assert(require("lib.util").v == 1)
                assert(require("app.inner").n == 1)
                assert(require("app.inner").n == 1, "modules are cached")
                local ok, err = pcall(require, "secretmod")
                assert(not ok and tostring(err):find("not found"))
                ok, err = pcall(require, "../escape")
                assert(not ok and tostring(err):find("invalid module name"))
                fret.notify("require ok")
                "#,
            ),
        ],
    );
    eval(
        &mut rt,
        &format!(
            "fret.pack.add({{ {{ dir = {} }}, {{ dir = {} }}, {{ dir = {} }} }})",
            lua_path(&app),
            lua_path(&lib),
            lua_path(&other)
        ),
    );
    assert_eq!(notes(&rt.load_eager_plugins().unwrap()), vec!["require ok"]);
}

#[test]
fn dependencies_load_first_even_when_registered_later() {
    let tmp = Tmp::new("deps_order");
    let mut rt = tmp.runtime();
    let base = tmp.plugin(
        "base",
        Some("name = \"base\"\n"),
        &[("plugin/init.lua", r#"fret.notify("base")"#)],
    );
    let top = tmp.plugin(
        "top",
        Some("name = \"top\"\ndependencies = [\"base\"]\n"),
        &[("plugin/init.lua", r#"fret.notify("top")"#)],
    );
    eval(
        &mut rt,
        &format!(
            "fret.pack.add({{ {{ dir = {} }}, {{ dir = {} }} }})",
            lua_path(&top),
            lua_path(&base)
        ),
    );
    assert_eq!(notes(&rt.load_eager_plugins().unwrap()), vec!["base", "top"]);
    // Already loaded plugins are not loaded twice.
    assert!(rt.load_eager_plugins().unwrap().is_empty());
}

#[test]
fn dependency_cycle_is_an_error() {
    let tmp = Tmp::new("deps_cycle");
    let mut rt = tmp.runtime();
    let a = tmp.plugin("a", Some("name = \"a\"\ndependencies = [\"b\"]\n"), &[]);
    let b = tmp.plugin("b", Some("name = \"b\"\ndependencies = [\"a\"]\n"), &[]);
    eval(
        &mut rt,
        &format!(
            "fret.pack.add({{ {{ dir = {} }}, {{ dir = {} }} }})",
            lua_path(&a),
            lua_path(&b)
        ),
    );
    assert!(
        rt.load_eager_plugins()
            .unwrap_err()
            .to_string()
            .contains("cyclic plugin dependency")
    );
}

#[test]
fn plugin_errors_name_the_plugin_and_file_and_set_error_status() {
    let tmp = Tmp::new("plugin_err");
    let mut rt = tmp.runtime();
    let dir = tmp.plugin("broken", None, &[("plugin/init.lua", "local x = nil\nx.y = 1\n")]);
    let err = add_and_load(&mut rt, &dir, "broken").unwrap_err().to_string();
    assert!(err.contains("plugin 'broken'") && err.contains("init.lua:2"), "{err}");
    assert!(matches!(rt.list_plugins()[0].status, PluginStatus::Error(_)));
}

#[test]
fn setup_receives_opts_or_empty_table_and_config_replaces_setup() {
    let tmp = Tmp::new("setup_opts");
    let mut rt = tmp.runtime();
    let module = r#"return { setup = function(o) fret.notify("setup " .. tostring(o.x)) end }"#;
    let with_opts = tmp.plugin("with-opts", None, &[("lua/with-opts.lua", module)]);
    let no_opts = tmp.plugin("no-opts", None, &[("lua/no-opts/init.lua", module)]);
    let with_config = tmp.plugin("with-config", None, &[("lua/with-config.lua", module)]);
    eval(
        &mut rt,
        &format!(
            r#"fret.pack.add({{
                {{ dir = {}, opts = {{ x = 5 }} }},
                {{ dir = {} }},
                {{ dir = {}, opts = {{ x = 9 }}, config = function() fret.notify("config ran") end }},
            }})"#,
            lua_path(&with_opts),
            lua_path(&no_opts),
            lua_path(&with_config)
        ),
    );
    assert_eq!(
        notes(&rt.load_eager_plugins().unwrap()),
        vec!["setup 5", "setup nil", "config ran"]
    );
}

#[test]
fn fret_version_requirement_blocks_and_commit_override_bypasses() {
    let tmp = Tmp::new("version_req");
    let dir = tmp.plugin(
        "future",
        Some("name = \"future\"\nfret = \">=99.0\"\n"),
        &[("plugin/init.lua", r#"fret.notify("future loaded")"#)],
    );
    let mut cfg = tmp.config();
    cfg.version = "0.9.0".to_owned();
    cfg.fret_commit = Some("abc123".to_owned());
    let mut rt = LuaRuntime::new(cfg).unwrap();
    eval(&mut rt, &format!("fret.pack.add({{ dir = {} }})", lua_path(&dir)));
    let err = rt.load_eager_plugins().unwrap_err().to_string();
    assert!(
        err.contains("requires fret '>=99.0'") && err.contains("0.9.0"),
        "{err}"
    );
    assert!(matches!(rt.list_plugins()[0].status, PluginStatus::Error(_)));

    eval(
        &mut rt,
        &format!(r#"fret.pack.add({{ dir = {}, fret = "wrong" }})"#, lua_path(&dir)),
    );
    assert!(rt.load_eager_plugins().is_err());
    eval(
        &mut rt,
        &format!(r#"fret.pack.add({{ dir = {}, fret = "abc123" }})"#, lua_path(&dir)),
    );
    assert_eq!(notes(&rt.load_eager_plugins().unwrap()), vec!["future loaded"]);
}

#[test]
fn version_requirement_operators() {
    for (cur, req, ok) in [
        ("0.8.0", ">=0.8", true),
        ("0.7.9", ">=0.8", false),
        ("1.0.0", ">0.9, <2", true),
        ("2.0.0", ">0.9, <2", false),
        ("1.2.3", "=1.2.3", true),
        ("1.2.3", "==1.2.4", false),
        ("1.2.3", "<=1.2.3", true),
        ("v1.2.3-dev", "1.2", true),
        ("1.1.0", "1.2", false),
        ("1.0.0", "", true),
        ("dev", ">=9", true),
        ("1.0.0", ">=garbage", true),
    ] {
        assert_eq!(satisfies_fret_version(cur, req), ok, "{cur} vs {req}");
    }
}

// --- fret.pack.add specs, plugins.toml, manifests, lockfile -----------------------------------------

#[test]
fn pack_add_spec_forms_and_name_derivation() {
    let tmp = Tmp::new("pack_forms");
    let mut rt = tmp.runtime();
    let sub = tmp.plugin("mono", None, &[("tools/plugin/init.lua", "")]);
    eval(
        &mut rt,
        &format!(
            r#"
            fret.pack.add("https://github.com/user/fret-thing.git")
            fret.pack.add({{ "https://github.com/user/positional" }})
            fret.pack.add({{ {{ dir = {}, subdir = "tools" }}, "https://example.test/x/listed" }})
            "#,
            lua_path(&sub)
        ),
    );
    let mut names: Vec<String> = rt.list_plugins().into_iter().map(|p| p.name).collect();
    names.sort();
    assert_eq!(names, vec!["fret-thing", "listed", "positional", "tools"]);
    assert!(eval_err(&mut rt, "fret.pack.add(5)").contains("fret.pack.add expects"));
    assert!(eval_err(&mut rt, "fret.pack.add({ name = \"x\" })").contains("'src' or 'dir'"));
    assert!(eval_err(&mut rt, r#"fret.pack.add({ dir = "/x", opts = 5 })"#).contains("'opts' must be"));
    assert!(eval_err(&mut rt, r#"fret.pack.add({ dir = "/x", config = 5 })"#).contains("'config' must be"));
    assert!(eval_err(&mut rt, r#"fret.pack.add({ dir = "/x", event = "nope" })"#).contains("unknown event"));
    assert!(eval_err(&mut rt, r#"fret.pack.add({ dir = "/x", keys = 5 })"#).contains("'keys' must be"));
}

#[test]
fn lazy_specs_accept_lists_and_string_keys() {
    let tmp = Tmp::new("lazy_lists");
    let mut rt = tmp.runtime();
    let dir = tmp.plugin(
        "multi",
        None,
        &[(
            "plugin/init.lua",
            r#"fret.command("m-one", function() fret.notify("one") end)"#,
        )],
    );
    eval(
        &mut rt,
        &format!(
            r#"fret.pack.add({{ dir = {}, cmd = {{ "m-one", "m-two" }}, event = {{ "startup", "quit" }}, keys = "<F5>" }})"#,
            lua_path(&dir)
        ),
    );
    assert!(rt.has_command("m-two"));
    assert!(rt.has_lazy_key(Mode::Normal, "<F5>"));
    assert!(!rt.has_lazy_key(Mode::Insert, "<F5>"));
    let info = &rt.list_plugins()[0];
    assert_eq!(info.lazy_events, vec![LuaEvent::Startup, LuaEvent::Quit]);
    // Loading through one trigger loads the plugin once; the other triggers then do nothing.
    let (_, actions) = rt.emit_event(LuaEvent::Quit, BTreeMap::new());
    assert!(
        actions
            .iter()
            .any(|a| matches!(a, LuaAction::RegisterCommand { name, .. } if name == "m-one"))
    );
    assert_eq!(rt.list_plugins()[0].status, PluginStatus::Loaded);
    assert!(rt.trigger_lazy_key(Mode::Normal, "<F5>").unwrap().is_empty());
    assert!(!rt.has_command("m-two"));
}

#[test]
fn plugins_toml_parses_every_field() {
    let parsed = parse_plugins_toml(
        r#"
        [[plugin]]
        src = "https://github.com/kjmcnamara1/fret-plugins"
        subdir = "keepassxc"
        version = "v1.0"
        fret = "abc"
        trusted = true
        opts = { database = "~/Passwords.kdbx", nested = { n = 1 } }
        event = ["load_finished"]
        cmd = ["kp"]
        keys = ["<Leader>k"]

        [[plugin]]
        dir = "~/dev/local-plugin"
        name = "local"
        "#,
    )
    .unwrap();
    assert_eq!(parsed.plugin.len(), 2);
    let first = &parsed.plugin[0];
    assert_eq!(first.version.as_deref(), Some("v1.0"));
    assert_eq!(first.fret.as_deref(), Some("abc"));
    assert!(first.trusted);
    assert_eq!((first.event.len(), first.cmd.len(), first.keys.len()), (1, 1, 1));
    assert_eq!(parsed.plugin[1].name.as_deref(), Some("local"));
    assert!(!parsed.plugin[1].trusted);
    assert!(parse_plugins_toml("").unwrap().plugin.is_empty());
    assert!(parse_plugins_toml("[[plugin]]\nsrc = 5\n").is_err());
}

#[test]
fn plugins_toml_opts_reach_setup_and_bad_event_is_rejected() {
    let tmp = Tmp::new("toml_opts");
    let mut rt = tmp.runtime();
    let dir = tmp.plugin(
        "tomlplug",
        None,
        &[(
            "lua/tomlplug.lua",
            r#"return { setup = function(o) fret.notify(o.db .. ":" .. o.nested.n) end }"#,
        )],
    );
    let toml_path = tmp.config_dir().join("plugins.toml");
    fs::write(
        &toml_path,
        format!(
            "[[plugin]]\ndir = {}\nopts = {{ db = \"x\", nested = {{ n = 2 }} }}\n",
            lua_path(&dir)
        ),
    )
    .unwrap();
    assert_eq!(rt.load_plugins_toml(&toml_path).unwrap(), 1);
    assert_eq!(notes(&rt.load_eager_plugins().unwrap()), vec!["x:2"]);

    fs::write(&toml_path, "[[plugin]]\ndir = \"/x\"\nevent = [\"nope\"]\n").unwrap();
    assert!(
        rt.load_plugins_toml(&toml_path)
            .unwrap_err()
            .to_string()
            .contains("unknown plugin event")
    );
}

#[test]
fn manifest_defaults_and_option_fields() {
    let m = parse_plugin_manifest("").unwrap();
    assert_eq!(m.name, None);
    assert!(m.dependencies.is_empty() && m.option.is_empty() && !m.permissions.has_any());
    let m = parse_plugin_manifest(
        r#"
        name = "kp"
        description = "KeePassXC"
        [permissions]
        pages = ["*"]
        [[option]]
        name = "database"
        type = "path"
        description = "Database file"
        [[option]]
        name = "token"
        type = "secret"
        "#,
    )
    .unwrap();
    assert_eq!(m.description, "KeePassXC");
    assert!(m.permissions.has_any());
    assert_eq!(m.option.len(), 2);
    assert_eq!(
        (m.option[1].name.as_str(), m.option[1].kind.as_str()),
        ("token", "secret")
    );
    assert!(m.option[1].description.is_empty());
    assert!(parse_plugin_manifest("dependencies = \"x\"").is_err());
}

#[test]
fn pack_lock_missing_file_is_empty_and_bad_json_is_error() {
    let tmp = Tmp::new("lock");
    assert_eq!(
        PackLock::load(&tmp.path.join("absent.json")).unwrap(),
        PackLock::default()
    );
    let bad = tmp.path.join("bad.json");
    fs::write(&bad, "{not json").unwrap();
    assert!(PackLock::load(&bad).is_err());
    let nested = tmp.path.join("a/b/fret-pack-lock.json");
    PackLock::default().save(&nested).unwrap();
    assert_eq!(PackLock::load(&nested).unwrap(), PackLock::default());
}

// --- config.lua -----------------------------------------------------------------------------------

#[test]
fn config_lua_runs_requires_config_modules_and_then_plugins() {
    let tmp = Tmp::new("config_lua");
    let cfg = tmp.config_dir();
    fs::create_dir_all(cfg.join("lua/nested")).unwrap();
    fs::write(cfg.join("helper.lua"), "return { v = 'top' }").unwrap();
    fs::write(cfg.join("lua/nested/init.lua"), "return { v = 'nested' }").unwrap();
    let plug = tmp.plugin(
        "after",
        None,
        &[("plugin/init.lua", r#"fret.notify("plugin after config")"#)],
    );
    fs::write(
        cfg.join("config.lua"),
        format!(
            r#"
            assert(require("helper").v == "top")
            assert(require("nested").v == "nested")
            assert(type(io.open) == "function", "config.lua has the full standard library")
            c.zoom.default = 120
            fret.notify("config ran")
            fret.pack.add({{ dir = {} }})
            "#,
            lua_path(&plug)
        ),
    )
    .unwrap();
    let mut rt = tmp.runtime();
    let actions = rt.load_config_lua(&cfg.join("config.lua")).unwrap();
    assert_eq!(notes(&actions), vec!["config ran", "plugin after config"]);
    assert!(
        actions
            .iter()
            .any(|a| matches!(a, LuaAction::SetSetting { name, .. } if name == "zoom.default"))
    );
}

#[test]
fn config_lua_missing_file_still_loads_plugins_toml() {
    let tmp = Tmp::new("config_missing");
    let plug = tmp.plugin("fromtoml", None, &[("plugin/init.lua", r#"fret.notify("toml plugin")"#)]);
    fs::write(
        tmp.config_dir().join("plugins.toml"),
        format!("[[plugin]]\ndir = {}\n", lua_path(&plug)),
    )
    .unwrap();
    let mut rt = tmp.runtime();
    let actions = rt.load_config_lua(&tmp.config_dir().join("config.lua")).unwrap();
    assert_eq!(notes(&actions), vec!["toml plugin"]);
}

#[test]
fn config_lua_errors_name_the_file_and_line() {
    let tmp = Tmp::new("config_err");
    let path = tmp.config_dir().join("config.lua");
    fs::write(&path, "fret.notify('ok')\nerror('bad config')\n").unwrap();
    let mut rt = tmp.runtime();
    let err = rt.load_config_lua(&path).unwrap_err().to_string();
    assert!(
        err.contains("error loading") && err.contains("config.lua:2") && err.contains("bad config"),
        "{err}"
    );
    fs::write(&path, "local = = 1").unwrap();
    let mut rt = tmp.runtime();
    assert!(
        rt.load_config_lua(&path)
            .unwrap_err()
            .to_string()
            .contains("config.lua:1")
    );
}

#[test]
fn config_lua_spec_wins_over_plugins_toml_for_same_plugin() {
    let tmp = Tmp::new("config_wins");
    let module = r#"return { setup = function(o) fret.notify("from " .. o.from) end }"#;
    let plug = tmp.plugin("same", None, &[("lua/same.lua", module)]);
    fs::write(
        tmp.config_dir().join("plugins.toml"),
        format!("[[plugin]]\ndir = {}\nopts = {{ from = \"toml\" }}\n", lua_path(&plug)),
    )
    .unwrap();
    let path = tmp.config_dir().join("config.lua");
    fs::write(
        &path,
        format!(
            r#"fret.pack.add({{ dir = {}, opts = {{ from = "lua" }} }})"#,
            lua_path(&plug)
        ),
    )
    .unwrap();
    let mut rt = tmp.runtime();
    assert_eq!(notes(&rt.load_config_lua(&path).unwrap()), vec!["from lua"]);
}

#[test]
fn eval_chunk_errors_include_chunk_name() {
    let tmp = Tmp::new("chunk_err");
    let mut rt = tmp.runtime();
    let err = rt.eval_chunk("my-chunk", "error('x')").unwrap_err().to_string();
    assert!(err.contains("Lua error in my-chunk"), "{err}");
}

// --- --lua-types ----------------------------------------------------------------------------------

#[test]
fn lua_types_list_every_mode_event_and_api_function() {
    let out = generate_lua_types(&[]);
    assert!(out.contains("---@alias fret.SettingName string"));
    for event in LuaEvent::ALL {
        assert!(
            out.contains(&format!("\"{}\"", event.as_str())),
            "event {}",
            event.as_str()
        );
    }
    for mode in Mode::ALL {
        assert!(
            out.contains(&format!("\"{}\"", mode.as_str())),
            "mode {}",
            mode.as_str()
        );
    }
    for func in [
        "fret.set",
        "fret.get",
        "fret.theme",
        "fret.bind",
        "fret.unbind",
        "fret.keymap.set",
        "fret.keymap.del",
        "fret.command",
        "fret.on",
        "fret.off",
        "fret.group",
        "fret.defer",
        "fret.every",
        "fret.notify",
        "fret.message",
        "fret.store",
        "fret.statusbar.widget",
        "fret.pack.add",
        "fret.url",
        "fret.title",
        "fret.mode",
        "fret.tabs",
        "fret.count",
        "fret.enter_mode",
        "fret.select_tab",
        "fret.close_tab",
        "fret.move_tab",
        "fret.run",
        "fret.open",
        "fret.history",
        "fret.bookmarks",
        "fret.quickmarks",
        "fret.set_bookmarks",
        "fret.set_quickmarks",
        "fret.answer_fileselect",
        "fret.spawn",
        "fret.which",
        "fret.json.encode",
        "fret.json.decode",
        "fret.secret.get",
        "fret.ui.select",
        "fret.ui.input",
        "fret.ui.pick_files",
        "fret.ui.float",
        "fret.ui.panel",
        "fret.ui.page",
        "fret.ui.css",
        "fret.page.type",
        "fret.page.key",
        "fret.page.fill_login",
        "fret.page.eval",
        "fret.page.css",
        "fret.page.selection",
        "fret.page.hint",
    ] {
        assert!(out.contains(&format!("function {func}(")), "missing {func}");
    }
}

#[test]
fn lua_types_sort_settings_and_mark_map_settings_as_tables() {
    let settings = vec![
        ("z.last".to_owned(), "string".to_owned(), "Last".to_owned()),
        ("a.first".to_owned(), "boolean".to_owned(), "First".to_owned()),
    ];
    let out = generate_lua_types(&settings);
    assert!(out.contains(r#"---@alias fret.SettingName "a.first"|"z.last""#), "{out}");
    assert!(out.contains("---@class fret.c.a") && out.contains("---@field first boolean First"));
}

/// Every `fret.*` function the type file declares must exist at runtime, so the annotations never drift.
#[test]
fn lua_types_functions_exist_at_runtime() {
    let tmp = Tmp::new("types_runtime");
    let mut rt = tmp.runtime();
    let out = generate_lua_types(&[]);
    for line in out.lines() {
        let Some(rest) = line.strip_prefix("function ") else {
            continue;
        };
        let name = rest.split('(').next().unwrap();
        let path: Vec<&str> = name.split(['.', ':']).collect();
        if path.len() < 2 || path[0] != "fret" || name.contains(':') {
            continue;
        }
        let expr = path.join(".");
        eval(&mut rt, &format!("assert(type({expr}) == 'function', '{expr}')"));
    }
}
