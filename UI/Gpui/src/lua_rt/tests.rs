/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crate::contract::{
    FloatPosition, HighlightKind, LuaAction, LuaEvent, LuaHostSnapshot, LuaTabInfo, MessageLevel, Mode, OpenTarget,
    PanelSide, SettingValue,
};

use super::{
    LuaRuntime, LuaRuntimeConfig, PackLock, PackLockEntry, PluginPermissions, PluginStatus, generate_lua_types,
    git_install_plugin, git_update_plugin, parse_plugin_manifest, parse_plugins_toml,
};

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(label: &str) -> Self {
        let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("fret_lua_rt_{label}_{pid}_{id}"));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn runtime(&self) -> LuaRuntime {
        let cfg_dir = self.path.join("config");
        let data_dir = self.path.join("data");
        fs::create_dir_all(&cfg_dir).expect("create config dir");
        fs::create_dir_all(&data_dir).expect("create data dir");
        LuaRuntime::new(LuaRuntimeConfig::new(cfg_dir, data_dir)).expect("create LuaRuntime")
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn sample_snapshot() -> LuaHostSnapshot {
    LuaHostSnapshot {
        url: "https://example.com/docs".to_owned(),
        title: "Example Docs".to_owned(),
        mode: Mode::Normal,
        count: Some(3),
        tabs: vec![
            LuaTabInfo {
                index: 1,
                title: "First".to_owned(),
                url: "https://one.example".to_owned(),
                current: false,
                pinned: true,
            },
            LuaTabInfo {
                index: 2,
                title: "Second".to_owned(),
                url: "https://example.com/docs".to_owned(),
                current: true,
                pinned: false,
            },
        ],
    }
}

#[test]
fn config_proxy_nested_reads_writes_and_hb_alias() {
    let tmp = TempDirGuard::new("proxy");
    let mut rt = tmp.runtime();
    rt.set_cached_setting("tabs.position", SettingValue::String("top".to_owned()));

    let actions = rt
        .eval_chunk(
            "test",
            r##"
            assert(hb == nil and rt == nil and fret ~= nil)
            assert(fret.platform == "linux" or fret.platform == "macos" or fret.platform == "windows")
            assert(fret.version ~= "")
            assert(c.tabs.position == "top")
            c.tabs.position = "left"
            assert(c.tabs.position == "left")
            c.colors.statusbar.private.bg = "#b48ead"
            assert(c.colors.statusbar.private.bg == "#b48ead")
            c.url.searchengines.g = "https://google.com/search?q={}"
            assert(c.url.searchengines.g == "https://google.com/search?q={}")
            assert(fret.get("tabs.position") == "left")
            fret.set("content.javascript.enabled", false, "*.example.org")
            fret.theme("cat", { palette = { base = "#1e1e2e", fg = "#cdd6f4" }, colors = { ["tabs.bar.bg"] = "#181825" } })
            local count = 0
            for k, v in pairs(c.url.searchengines) do
                if k == "g" and v:find("google") then count = count + 1 end
            end
            assert(count == 1)
            "##,
        )
        .expect("eval proxy script");

    assert!(actions.contains(&LuaAction::SetSetting {
        name: "tabs.position".to_owned(),
        value: SettingValue::String("left".to_owned()),
        pattern: None,
    }));
    assert!(actions.contains(&LuaAction::SetSetting {
        name: "colors.statusbar.private.bg".to_owned(),
        value: SettingValue::String("#b48ead".to_owned()),
        pattern: None,
    }));
    assert!(actions.iter().any(|action| matches!(
        action,
        LuaAction::SetSetting {
            name,
            value: SettingValue::StringMap(map),
            pattern: None,
        } if name == "url.searchengines" && map.get("g").is_some()
    )));
    assert!(actions.contains(&LuaAction::SetSetting {
        name: "content.javascript.enabled".to_owned(),
        value: SettingValue::Bool(false),
        pattern: Some("*.example.org".to_owned()),
    }));
    assert!(
        actions
            .iter()
            .any(|a| matches!(a, LuaAction::DefineTheme { name, .. } if name == "cat"))
    );
}

#[test]
fn bind_keymap_closures_and_invoke_lua_call() {
    let tmp = TempDirGuard::new("keymap");
    let mut rt = tmp.runtime();

    let actions = rt
        .eval_chunk(
            "test",
            r#"
            local cmd = fret.bind("<Ctrl-x>", function()
                fret.notify("bound hit", "info")
            end)
            assert(cmd:match("^lua%-call %d+$"))
            fret.unbind("gg")
            fret.keymap.set({ "normal", "insert" }, "<Alt-k>", function()
                fret.notify("keymap hit", "warning")
            end, { desc = "Custom action", pattern = "*.example.com" })
            fret.keymap.del({ "insert" }, "<Alt-k>")
            "#,
        )
        .expect("eval keymap");

    let first_call_id = actions
        .iter()
        .find_map(|a| match a {
            LuaAction::BindKey {
                mode: Mode::Normal,
                keys,
                command,
                ..
            } if keys == "<Ctrl-x>" => command.strip_prefix("lua-call ").and_then(|n| n.parse::<u64>().ok()),
            _ => None,
        })
        .expect("find first lua-call");

    assert!(actions.contains(&LuaAction::UnbindKey {
        mode: Mode::Normal,
        keys: "gg".to_owned(),
    }));
    assert!(actions.contains(&LuaAction::UnbindKey {
        mode: Mode::Insert,
        keys: "<Alt-k>".to_owned(),
    }));

    let keymap_call_id = actions
        .iter()
        .find_map(|a| match a {
            LuaAction::BindKey {
                mode: Mode::Normal,
                keys,
                command,
                desc,
                pattern,
            } if keys == "<Alt-k>"
                && desc.as_deref() == Some("Custom action")
                && pattern.as_deref() == Some("*.example.com") =>
            {
                command.strip_prefix("lua-call ").and_then(|n| n.parse::<u64>().ok())
            }
            _ => None,
        })
        .expect("find keymap lua-call");

    let fired1 = rt.invoke_lua_call(first_call_id).expect("invoke bind");
    assert_eq!(
        fired1,
        vec![LuaAction::Notify {
            text: "bound hit".to_owned(),
            level: MessageLevel::Info,
        }]
    );

    let fired2 = rt.invoke_lua_call(keymap_call_id).expect("invoke keymap");
    assert_eq!(
        fired2,
        vec![LuaAction::Notify {
            text: "keymap hit".to_owned(),
            level: MessageLevel::Warning,
        }]
    );
}

#[test]
fn commands_and_completions() {
    let tmp = TempDirGuard::new("commands");
    let mut rt = tmp.runtime();

    let actions = rt
        .eval_chunk(
            "test",
            r#"
            fret.command("greet", function(args)
                fret.notify("hello " .. args)
            end, "Greet someone")
            fret.command("wiki", function(args)
                fret.open("https://wiki.example/" .. args, "tab")
            end, {
                desc = "Open wiki",
                complete = function(arglead)
                    return {
                        "rust",
                        { name = arglead .. "-guide", desc = "Guide page" },
                    }
                end,
            })
            "#,
        )
        .expect("register commands");

    assert!(actions.contains(&LuaAction::RegisterCommand {
        name: "greet".to_owned(),
        desc: "Greet someone".to_owned(),
    }));
    assert!(rt.has_command("wiki"));
    assert_eq!(rt.list_commands().len(), 2);

    let completions = rt.complete_command("wiki", "lua").expect("complete");
    assert_eq!(
        completions,
        vec![
            ("rust".to_owned(), None),
            ("lua-guide".to_owned(), Some("Guide page".to_owned())),
        ]
    );

    let run_actions = rt.invoke_command("wiki", "rust").expect("invoke wiki");
    assert_eq!(
        run_actions,
        vec![LuaAction::OpenUrl {
            url: "https://wiki.example/rust".to_owned(),
            target: OpenTarget::Tab,
        }]
    );
}

#[test]
fn events_groups_once_pattern_and_cancellation() {
    let tmp = TempDirGuard::new("events");
    let mut rt = tmp.runtime();

    rt.eval_chunk(
        "test",
        r#"
        local g = fret.group("nav", { clear = true })
        fret.on("url_changed", { group = g, pattern = "*.example.com" }, function(e)
            fret.notify("matched " .. e.url)
        end)
        local removable = fret.on("url_changed", function(e)
            fret.notify("removed")
        end)
        fret.off(removable)
        fret.on("url_changed", { once = true }, function(e)
            fret.notify("once")
        end)
        fret.on("command_before", function(e)
            if e.name == "blocked-cmd" then
                fret.notify("cancelled")
                return true
            end
        end)
        "#,
    )
    .expect("setup events");

    let mut fields = BTreeMap::new();
    fields.insert("url".to_owned(), "https://sub.example.com/page".to_owned());
    let (cancelled, actions) = rt.emit_event(LuaEvent::UrlChanged, fields.clone());
    assert!(!cancelled);
    assert_eq!(actions.len(), 2);

    // Second emit: once hook must not fire again.
    let (_, actions2) = rt.emit_event(LuaEvent::UrlChanged, fields);
    assert_eq!(actions2.len(), 1);

    // Non-matching URL skips pattern hook.
    let mut other = BTreeMap::new();
    other.insert("url".to_owned(), "https://other.org/".to_owned());
    let (_, actions3) = rt.emit_event(LuaEvent::UrlChanged, other);
    assert!(actions3.is_empty());

    // Clearing group removes remaining hook.
    rt.eval_chunk("clear", r#"fret.group("nav", { clear = true })"#)
        .expect("clear group");
    let mut fields_after = BTreeMap::new();
    fields_after.insert("url".to_owned(), "https://sub.example.com/".to_owned());
    let (_, actions4) = rt.emit_event(LuaEvent::UrlChanged, fields_after);
    assert!(actions4.is_empty());

    // command_before cancellation.
    let mut cmd_fields = BTreeMap::new();
    cmd_fields.insert("name".to_owned(), "blocked-cmd".to_owned());
    let (blocked, cancel_actions) = rt.emit_event(LuaEvent::CommandBefore, cmd_fields);
    assert!(blocked);
    assert_eq!(
        cancel_actions,
        vec![LuaAction::Notify {
            text: "cancelled".to_owned(),
            level: MessageLevel::Info,
        }]
    );
}

#[test]
fn timers_defer_every_clamp_and_stop() {
    let tmp = TempDirGuard::new("timers");
    let mut rt = tmp.runtime();

    rt.eval_chunk(
        "test",
        r#"
        fret.defer(5, function() fret.notify("once") end)
        local h = fret.every(1, function() fret.notify("tick") end)
        local stopped = fret.every(10, function() fret.notify("never") end)
        stopped:stop()
        assert(type(h.stop) == "function")
        "#,
    )
    .expect("setup timers");

    assert!(rt.next_timer_deadline().is_some());
    let now = Instant::now();
    // 1ms repeating timer must be clamped to at least 10ms.
    let early = rt.poll_timers(now + Duration::from_millis(7));
    assert_eq!(
        early,
        vec![LuaAction::Notify {
            text: "once".to_owned(),
            level: MessageLevel::Info,
        }]
    );

    let later = rt.poll_timers(now + Duration::from_millis(20));
    assert_eq!(
        later,
        vec![LuaAction::Notify {
            text: "tick".to_owned(),
            level: MessageLevel::Info,
        }]
    );
}

#[test]
fn store_persistence_and_plugin_isolation() {
    let tmp = TempDirGuard::new("store");
    {
        let mut rt = tmp.runtime();
        rt.eval_chunk(
            "write",
            r#"
            local s = fret.store("prefs")
            s.set("theme", "nord")
            s:set("count", 42)
            assert(s.get("theme") == "nord")
            assert(s:all().count == 42)
            "#,
        )
        .expect("write store");
    }

    let mut rt2 = tmp.runtime();
    rt2.eval_chunk(
        "read",
        r#"
        local s = fret.store("prefs")
        assert(s.get("theme") == "nord")
        assert(s.get("count") == 42)
        s.clear()
        assert(s.get("theme") == nil)
        "#,
    )
    .expect("read store");

    // Verify plugin store isolation using two local plugins.
    let p1 = tmp.path.join("p1");
    let p2 = tmp.path.join("p2");
    fs::create_dir_all(p1.join("plugin")).unwrap();
    fs::create_dir_all(p2.join("plugin")).unwrap();
    fs::write(
        p1.join("plugin/init.lua"),
        r#"fret.store().set("owner", "p1"); assert(fret.store().get("owner") == "p1")"#,
    )
    .unwrap();
    fs::write(
        p2.join("plugin/init.lua"),
        r#"assert(fret.store().get("owner") == nil); fret.store().set("owner", "p2")"#,
    )
    .unwrap();

    rt2.eval_chunk(
        "plugins",
        &format!(
            r#"fret.pack.add({{ {{ dir = {:?}, name = "p1" }}, {{ dir = {:?}, name = "p2" }} }})"#,
            p1.to_string_lossy(),
            p2.to_string_lossy()
        ),
    )
    .expect("add plugins");
    rt2.load_eager_plugins().expect("load plugins");
}

#[test]
fn statusbar_widget_normal_error_and_timeout_eviction() {
    let tmp = TempDirGuard::new("widget");
    let mut rt = tmp.runtime();

    rt.eval_chunk(
        "widgets",
        r#"
        fret.statusbar.widget("ok", function() return "42%" end)
        fret.statusbar.widget("boom", function() error("fail") end)
        fret.statusbar.widget("spin", function() while true do end end)
        "#,
    )
    .expect("register widgets");

    assert_eq!(rt.eval_statusbar_widget("ok").as_deref(), Some("42%"));
    assert!(rt.has_statusbar_widget("ok"));

    assert_eq!(rt.eval_statusbar_widget("boom"), None);
    assert!(!rt.has_statusbar_widget("boom"));

    let start = Instant::now();
    assert_eq!(rt.eval_statusbar_widget("spin"), None);
    assert!(start.elapsed() < Duration::from_millis(500));
    assert!(!rt.has_statusbar_widget("spin"));
}

#[test]
fn json_round_trip_and_null_nil() {
    let tmp = TempDirGuard::new("json");
    let mut rt = tmp.runtime();

    rt.eval_chunk(
        "json",
        r#"
        local decoded = fret.json.decode('{"a":1,"b":null,"c":[true,"x"]}')
        assert(decoded.a == 1)
        assert(decoded.b == nil)
        assert(decoded.c[1] == true)
        assert(decoded.c[2] == "x")
        local encoded = fret.json.encode({ name = "fret", items = { "one", "two" } })
        local back = fret.json.decode(encoded)
        assert(back.name == "fret")
        assert(back.items[1] == "one")
        assert(back.items[2] == "two")
        "#,
    )
    .expect("json round trip");
}

#[test]
fn host_queries_actions_and_data_resolvers() {
    let tmp = TempDirGuard::new("host");
    let mut rt = tmp.runtime();
    rt.update_snapshot(sample_snapshot());

    let actions = rt
        .eval_chunk(
            "host",
            r#"
            assert(fret.url() == "https://example.com/docs")
            assert(fret.title() == "Example Docs")
            assert(fret.mode() == "normal")
            assert(fret.count() == 3)
            local tabs = fret.tabs()
            assert(#tabs == 2)
            assert(tabs[1].index == 1 and tabs[1].pinned == true)
            assert(tabs[2].index == 2 and tabs[2].current == true)
            fret.enter_mode("caret", { frame = "main" })
            fret.select_tab(1)
            fret.close_tab(2)
            fret.move_tab(2, 1)
            fret.run("reload")
            fret.open("https://rust-lang.org", "tab-bg")
            fret.history("rust", function(entries, err)
                assert(err == nil)
                fret.notify("hist:" .. #entries .. ":" .. entries[1].url)
            end)
            fret.bookmarks(function(items)
                fret.notify("bm:" .. items[1].title)
            end)
            fret.quickmarks(function(items)
                fret.notify("qm:" .. items[1].name)
            end)
            fret.set_bookmarks({ { url = "https://a.test", title = "A" } }, function(ok)
                assert(ok == true)
                fret.notify("bm-saved")
            end)
            fret.set_quickmarks({ { name = "a", url = "https://a.test" } }, function(ok)
                assert(ok == true)
                fret.notify("qm-saved")
            end)
            fret.answer_fileselect(9, { "/tmp/a.txt" })
            "#,
        )
        .expect("eval host script");

    assert!(actions.contains(&LuaAction::EnterMode {
        mode: Mode::Caret,
        frame: Some("main".to_owned()),
    }));
    assert!(actions.contains(&LuaAction::AnswerFileselect {
        id: "9".to_owned(),
        paths: Some(vec!["/tmp/a.txt".to_owned()]),
    }));

    let hist_id = actions.iter().find_map(|a| match a {
        LuaAction::QueryHistory { request_id, .. } => Some(*request_id),
        _ => None,
    });
    let bm_id = actions.iter().find_map(|a| match a {
        LuaAction::QueryBookmarks { request_id } => Some(*request_id),
        _ => None,
    });
    let qm_id = actions.iter().find_map(|a| match a {
        LuaAction::QueryQuickmarks { request_id } => Some(*request_id),
        _ => None,
    });
    let set_bm_id = actions.iter().find_map(|a| match a {
        LuaAction::SetBookmarks { request_id, .. } => *request_id,
        _ => None,
    });
    let set_qm_id = actions.iter().find_map(|a| match a {
        LuaAction::SetQuickmarks { request_id, .. } => *request_id,
        _ => None,
    });

    assert_eq!(
        rt.resolve_history(
            hist_id.unwrap(),
            Some(vec![("https://rust-lang.org".to_owned(), "Rust".to_owned(), 100)]),
            None
        )
        .unwrap(),
        vec![LuaAction::Notify {
            text: "hist:1:https://rust-lang.org".to_owned(),
            level: MessageLevel::Info,
        }]
    );
    assert_eq!(
        rt.resolve_bookmarks(
            bm_id.unwrap(),
            Some(vec![("https://a.test".to_owned(), "Alpha".to_owned())]),
            None
        )
        .unwrap(),
        vec![LuaAction::Notify {
            text: "bm:Alpha".to_owned(),
            level: MessageLevel::Info,
        }]
    );
    assert_eq!(
        rt.resolve_quickmarks(
            qm_id.unwrap(),
            Some(vec![("g".to_owned(), "https://g.test".to_owned())]),
            None
        )
        .unwrap(),
        vec![LuaAction::Notify {
            text: "qm:g".to_owned(),
            level: MessageLevel::Info,
        }]
    );
    assert_eq!(
        rt.resolve_set_marks(set_bm_id.unwrap(), true, None).unwrap(),
        vec![LuaAction::Notify {
            text: "bm-saved".to_owned(),
            level: MessageLevel::Info,
        }]
    );
    assert_eq!(
        rt.resolve_set_marks(set_qm_id.unwrap(), true, None).unwrap(),
        vec![LuaAction::Notify {
            text: "qm-saved".to_owned(),
            level: MessageLevel::Info,
        }]
    );
}

#[test]
fn ui_overlays_prompts_and_page_callbacks() {
    let tmp = TempDirGuard::new("ui");
    let mut rt = tmp.runtime();
    rt.update_snapshot(sample_snapshot());

    let actions = rt
        .eval_chunk(
            "ui",
            r#"
            local f = fret.ui.float({
                title = "Info",
                lines = { { { "Hello", "title" } }, "Plain" },
                width = 40,
                position = "top-right",
                keys = { x = function(self) self:update({ title = "Updated" }) end },
                on_close = function() fret.notify("float-closed") end,
            })
            assert(f:is_open())

            local p = fret.ui.panel({
                title = "Tree",
                lines = { "Item 1" },
                side = "right",
                size = 280,
                keys = { ["<Return>"] = function(self, line) fret.notify("panel-line:" .. line) end },
                on_close = function() fret.notify("panel-closed") end,
            })
            p:focus()

            local pg = fret.ui.page({
                path = "popup.html",
                where = "float",
                width = 320,
                height = 240,
                on_message = function(name, data, page)
                    fret.notify("msg:" .. name .. ":" .. data.ok)
                    page:send("ack", { done = true })
                end,
            })
            pg:resize(400, 300)

            fret.ui.select({ "alpha", "beta" }, { prompt = "Pick" }, function(item, idx)
                fret.notify("picked:" .. item .. ":" .. idx)
            end)
            fret.ui.input({ prompt = "Name", default = "a", secret = true }, function(text)
                fret.notify("input:" .. text)
            end)
            fret.ui.pick_files({ prompt = "Files", multiple = true }, function(paths)
                fret.notify("files:" .. #paths)
            end)

            fret.page.eval("document.title", function(val, err, frame)
                assert(err == nil)
                fret.notify("eval:" .. val.title .. ":" .. frame)
            end, { frame = "focused" })
            fret.page.selection(function(text) fret.notify("sel:" .. text) end)
            fret.page.hint({
                selector = "a",
                action = function(el) fret.notify("hint:" .. el.text) end,
            })
            fret.page.type("hi")
            fret.page.key("<Tab>")
            fret.page.fill_login({ host = "example.com", username = "u", password = "p", submit = true })
            fret.page.css("body { color: red; }")
            "#,
        )
        .expect("eval ui/page");

    let float_id = actions
        .iter()
        .find_map(|a| match a {
            LuaAction::UiFloatOpen(f) if f.position == FloatPosition::TopRight => {
                assert_eq!(f.lines[0][0].highlight, HighlightKind::Title);
                Some(f.id)
            }
            _ => None,
        })
        .expect("float open");
    assert!(rt.float_has_key(float_id, "x"));
    let updated = rt.invoke_float_key(float_id, "x").expect("float key");
    assert!(matches!(updated.as_slice(), [LuaAction::UiFloatUpdate(f)] if f.title.as_deref() == Some("Updated")));
    let closed_f = rt.close_float(float_id).expect("close float");
    assert!(closed_f.contains(&LuaAction::UiFloatClose(float_id)));
    assert!(closed_f.contains(&LuaAction::Notify {
        text: "float-closed".to_owned(),
        level: MessageLevel::Info,
    }));

    let panel_id = actions
        .iter()
        .find_map(|a| match a {
            LuaAction::UiPanelOpen(p) if p.side == PanelSide::Right => Some(p.id),
            _ => None,
        })
        .expect("panel open");
    assert!(rt.panel_has_key(panel_id, "<Return>"));
    assert_eq!(
        rt.invoke_panel_key(panel_id, "<Return>", 2).unwrap(),
        vec![LuaAction::Notify {
            text: "panel-line:2".to_owned(),
            level: MessageLevel::Info,
        }]
    );
    let closed_p = rt.close_panel(panel_id).unwrap();
    assert!(closed_p.contains(&LuaAction::UiPanelClose(panel_id)));
    assert!(closed_p.contains(&LuaAction::Notify {
        text: "panel-closed".to_owned(),
        level: MessageLevel::Info,
    }));

    let page_id = actions
        .iter()
        .find_map(|a| match a {
            LuaAction::UiPageOpen { id, .. } => Some(*id),
            _ => None,
        })
        .expect("page open");
    let page_actions = rt.deliver_page_message(page_id, "ping", r#"{"ok":"yes"}"#).unwrap();
    assert!(page_actions.contains(&LuaAction::Notify {
        text: "msg:ping:yes".to_owned(),
        level: MessageLevel::Info,
    }));
    assert!(
        page_actions
            .iter()
            .any(|a| matches!(a, LuaAction::UiPageSend { id, name, .. } if *id == page_id && name == "ack"))
    );

    let select_id = actions
        .iter()
        .find_map(|a| match a {
            LuaAction::UiSelect { id, .. } => Some(*id),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        rt.resolve_ui_select(select_id, Some(1)).unwrap(),
        vec![LuaAction::Notify {
            text: "picked:beta:2".to_owned(),
            level: MessageLevel::Info,
        }]
    );

    let input_id = actions
        .iter()
        .find_map(|a| match a {
            LuaAction::UiInput { id, .. } => Some(*id),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        rt.resolve_ui_input(input_id, Some("alice".to_owned())).unwrap(),
        vec![LuaAction::Notify {
            text: "input:alice".to_owned(),
            level: MessageLevel::Info,
        }]
    );

    let pick_id = actions
        .iter()
        .find_map(|a| match a {
            LuaAction::UiPickFiles { id, .. } => Some(*id),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        rt.resolve_ui_pick_files(pick_id, Some(vec!["/a".to_owned(), "/b".to_owned()]))
            .unwrap(),
        vec![LuaAction::Notify {
            text: "files:2".to_owned(),
            level: MessageLevel::Info,
        }]
    );

    let eval_id = actions
        .iter()
        .find_map(|a| match a {
            LuaAction::PageEval { request_id, .. } => Some(*request_id),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        rt.resolve_page_eval(eval_id, Some(r#"{"title":"Hi"}"#), None, Some("f0"))
            .unwrap(),
        vec![LuaAction::Notify {
            text: "eval:Hi:f0".to_owned(),
            level: MessageLevel::Info,
        }]
    );

    let sel_id = actions
        .iter()
        .find_map(|a| match a {
            LuaAction::PageSelection { request_id } => Some(*request_id),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        rt.resolve_page_selection(sel_id, Some("quoted"), None).unwrap(),
        vec![LuaAction::Notify {
            text: "sel:quoted".to_owned(),
            level: MessageLevel::Info,
        }]
    );

    let hint_id = actions
        .iter()
        .find_map(|a| match a {
            LuaAction::PageHint { request_id, .. } => Some(*request_id),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        rt.resolve_page_hint(hint_id, Some("https://x"), Some("link"), None)
            .unwrap(),
        vec![LuaAction::Notify {
            text: "hint:link".to_owned(),
            level: MessageLevel::Info,
        }]
    );
}

#[test]
fn spawn_echo_and_which_sh() {
    let tmp = TempDirGuard::new("spawn");
    let mut rt = tmp.runtime();

    rt.eval_chunk(
        "spawn",
        r#"
        local sh = fret.which("sh")
        assert(sh ~= nil and #sh > 0)
        fret.spawn({ "echo", "hello" }, function(res)
            assert(res.error == nil)
            assert(res.code == 0)
            fret.notify("out:" .. res.stdout:gsub("%s+$", ""))
        end)
        fret.spawn("cat", { stdin = "piped" }, function(res)
            assert(res.code == 0)
            fret.notify("cat:" .. res.stdout)
        end)
        "#,
    )
    .expect("spawn commands");

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut collected = Vec::new();
    while collected.len() < 2 && Instant::now() < deadline {
        collected.extend(rt.poll_async());
        if collected.len() < 2 {
            thread::sleep(Duration::from_millis(10));
        }
    }
    assert!(collected.contains(&LuaAction::Notify {
        text: "out:hello".to_owned(),
        level: MessageLevel::Info,
    }));
    assert!(collected.contains(&LuaAction::Notify {
        text: "cat:piped".to_owned(),
        level: MessageLevel::Info,
    }));
}

#[test]
fn plugin_sandbox_dependencies_and_permissions() {
    let tmp = TempDirGuard::new("plugins");

    // tabrail-style plugin requiring `ui = true`.
    let tabrail = tmp.path.join("tabrail");
    fs::create_dir_all(tabrail.join("lua/tabrail")).unwrap();
    fs::write(
        tabrail.join("plugin.toml"),
        r#"
name = "tabrail"
description = "Sidebar tab rail"
fret = ">=0.8"
[permissions]
ui = true
"#,
    )
    .unwrap();
    fs::write(
        tabrail.join("lua/tabrail/init.lua"),
        r#"
local M = {}
function M.setup(opts)
    fret.ui.css(".tab { width: " .. tostring(opts.width or 200) .. "px; }")
end
return M
"#,
    )
    .unwrap();

    // passwords dependency plugin.
    let passwords = tmp.path.join("passwords");
    fs::create_dir_all(passwords.join("lua")).unwrap();
    fs::write(
        passwords.join("plugin.toml"),
        r#"
name = "passwords"
description = "Shared password helper"
fret = ">=0.8"
"#,
    )
    .unwrap();
    fs::write(
        passwords.join("lua/passwords.lua"),
        r#"
local M = {}
function M.format(user) return "user:" .. user end
return M
"#,
    )
    .unwrap();

    // proton-pass plugin depending on passwords with spawn + pages permissions.
    let proton = tmp.path.join("proton-pass");
    fs::create_dir_all(proton.join("lua")).unwrap();
    fs::write(
        proton.join("plugin.toml"),
        r#"
name = "proton-pass"
description = "Proton Pass integration"
fret = ">=0.8"
dependencies = ["passwords"]
[permissions]
spawn = true
pages = ["*"]
ui = true
[[option]]
name = "command"
type = "path"
description = "Path to pass-cli"
"#,
    )
    .unwrap();
    fs::write(
        proton.join("lua/proton-pass.lua"),
        r#"
local passwords = require("passwords")
local M = {}
function M.setup(opts)
    assert(os.execute == nil)
    assert(io == nil)
    assert(loadfile == nil)
    assert(fret.which("sh") ~= nil)
    fret.page.css("input { outline: none; }")
    fret.notify(passwords.format(opts.user or "anon"))
end
return M
"#,
    )
    .unwrap();

    // First attempt without approvals must deny permissions.
    let mut rt = tmp.runtime();
    rt.update_snapshot(sample_snapshot());
    rt.eval_chunk(
        "register",
        &format!(
            r#"
            fret.pack.add({{
                {{ dir = {:?}, opts = {{ width = 240 }} }},
                {{ dir = {:?}, opts = {{ user = "alice" }} }},
                {{ dir = {:?} }},
            }})
            "#,
            tabrail.to_string_lossy(),
            proton.to_string_lossy(),
            passwords.to_string_lossy(),
        ),
    )
    .expect("register plugins");

    let err = rt.load_eager_plugins().expect_err("unapproved permissions must fail");
    assert!(err.to_string().contains("permission"));
    assert_eq!(rt.list_plugins().len(), 3);

    // Approve requested permissions and reload.
    rt.approve_requested_permissions("tabrail").unwrap();
    rt.approve_requested_permissions("proton-pass").unwrap();
    let css_actions = rt.reload_plugin("tabrail").expect("reload tabrail");
    assert!(css_actions.contains(&LuaAction::UiCss {
        plugin: "tabrail".to_owned(),
        css: Some(".tab { width: 240px; }".to_owned()),
    }));

    let proton_actions = rt.reload_plugin("proton-pass").expect("reload proton-pass");
    assert!(proton_actions.contains(&LuaAction::PageCss("input { outline: none; }".to_owned())));
    assert!(proton_actions.contains(&LuaAction::Notify {
        text: "user:alice".to_owned(),
        level: MessageLevel::Info,
    }));

    // Trusted plugin bypasses sandbox restrictions.
    let trusted_dir = tmp.path.join("trusted");
    fs::create_dir_all(trusted_dir.join("plugin")).unwrap();
    fs::write(
        trusted_dir.join("plugin/init.lua"),
        r#"assert(type(os.execute) == "function")"#,
    )
    .unwrap();
    rt.eval_chunk(
        "trusted",
        &format!(
            r#"fret.pack.add({{ dir = {:?}, name = "trusted-plug", trusted = true }})"#,
            trusted_dir.to_string_lossy()
        ),
    )
    .unwrap();
    rt.load_eager_plugins().expect("trusted plugin loads");

    // Verify permission denial explicitly when revoked.
    rt.revoke_plugin_permissions("tabrail").unwrap();
    assert!(rt.reload_plugin("tabrail").is_err());

    // Sanity check manual PluginPermissions construction works cleanly.
    let _ = PluginPermissions {
        ui: true,
        ..PluginPermissions::default()
    };
}

#[test]
fn plugins_toml_manifest_lockfile_and_lazy_loading() {
    let tmp = TempDirGuard::new("toml_lazy");

    let toml_text = r#"
[[plugin]]
src = "https://github.com/kjmcnamara1/fret-plugins"
subdir = "noice"
[plugin.opts]
cmdline = true
"#;
    let parsed = parse_plugins_toml(toml_text).expect("parse plugins.toml");
    assert_eq!(parsed.plugin.len(), 1);
    assert_eq!(parsed.plugin[0].subdir.as_deref(), Some("noice"));

    let manifest = parse_plugin_manifest(
        r#"
name = "proton-pass"
description = "Pass manager"
fret = ">=0.8"
dependencies = ["passwords"]
[permissions]
spawn = true
pages = ["*"]
ui = true
[[option]]
name = "command"
type = "path"
description = "CLI path"
"#,
    )
    .expect("parse manifest");
    assert_eq!(manifest.name.as_deref(), Some("proton-pass"));
    assert_eq!(manifest.dependencies, vec!["passwords"]);
    assert!(manifest.permissions.spawn && manifest.permissions.ui);
    assert_eq!(manifest.option[0].name, "command");

    // Lockfile round-trip.
    let lock_path = tmp.path.join("fret-pack-lock.json");
    let mut lock = PackLock::default();
    lock.plugins.insert(
        "noice".to_owned(),
        PackLockEntry {
            src: "https://github.com/kjmcnamara1/fret-plugins".to_owned(),
            commit: "deadbeef".to_owned(),
            version: Some("main".to_owned()),
            subdir: Some("noice".to_owned()),
        },
    );
    lock.save(&lock_path).unwrap();
    assert_eq!(PackLock::load(&lock_path).unwrap(), lock);

    // Lazy loading on cmd, event, and keys.
    let cmd_plug = tmp.path.join("lazy-cmd");
    let ev_plug = tmp.path.join("lazy-ev");
    let key_plug = tmp.path.join("lazy-key");
    for d in [&cmd_plug, &ev_plug, &key_plug] {
        fs::create_dir_all(d.join("plugin")).unwrap();
    }
    fs::write(
        cmd_plug.join("plugin/init.lua"),
        r#"fret.command("lazy-hi", function(a) fret.notify("cmd:" .. a) end)"#,
    )
    .unwrap();
    fs::write(
        ev_plug.join("plugin/init.lua"),
        r#"fret.on("load_finished", function(e) fret.notify("ev:" .. e.url) end)"#,
    )
    .unwrap();
    fs::write(key_plug.join("plugin/init.lua"), r#"fret.notify("key-loaded")"#).unwrap();

    let mut rt = tmp.runtime();
    rt.eval_chunk(
        "lazy",
        &format!(
            r#"
            fret.pack.add({{
                {{ dir = {:?}, name = "lazy-cmd", cmd = "lazy-hi" }},
                {{ dir = {:?}, name = "lazy-ev", event = "load_finished" }},
                {{ dir = {:?}, name = "lazy-key", keys = {{ {{ "<Leader>p", mode = "normal" }} }} }},
            }})
            "#,
            cmd_plug.to_string_lossy(),
            ev_plug.to_string_lossy(),
            key_plug.to_string_lossy(),
        ),
    )
    .unwrap();
    assert!(rt.load_eager_plugins().unwrap().is_empty());
    assert!(rt.list_plugins().iter().all(|p| p.status == PluginStatus::Lazy));

    assert!(rt.has_command("lazy-hi"));
    assert_eq!(
        rt.invoke_command("lazy-hi", "world").unwrap(),
        vec![
            LuaAction::RegisterCommand {
                name: "lazy-hi".to_owned(),
                desc: String::new(),
            },
            LuaAction::Notify {
                text: "cmd:world".to_owned(),
                level: MessageLevel::Info,
            },
        ]
    );

    let mut fields = BTreeMap::new();
    fields.insert("url".to_owned(), "https://loaded.example".to_owned());
    let (_, ev_actions) = rt.emit_event(LuaEvent::LoadFinished, fields);
    assert_eq!(
        ev_actions,
        vec![LuaAction::Notify {
            text: "ev:https://loaded.example".to_owned(),
            level: MessageLevel::Info,
        }]
    );

    assert!(rt.has_lazy_key(Mode::Normal, "<Leader>p"));
    assert_eq!(
        rt.trigger_lazy_key(Mode::Normal, "<Leader>p").unwrap(),
        vec![LuaAction::Notify {
            text: "key-loaded".to_owned(),
            level: MessageLevel::Info,
        }]
    );
}

#[test]
fn lua_types_generator_contains_all_namespaces_and_nested_classes() {
    let settings = vec![
        (
            "tabs.position".to_owned(),
            "\"top\"|\"bottom\"|\"left\"|\"right\"".to_owned(),
            "Tab bar position".to_owned(),
        ),
        (
            "colors.statusbar.private.bg".to_owned(),
            "string".to_owned(),
            "Private statusbar background".to_owned(),
        ),
        (
            "url.searchengines".to_owned(),
            "table<string, string>".to_owned(),
            "Search engines".to_owned(),
        ),
    ];
    let out = generate_lua_types(&settings);
    for needle in [
        "---@meta",
        "---@alias fret.Mode",
        "---@alias fret.Event",
        "---@alias fret.SettingName",
        "fret = {}",
        "fret.keymap = {}",
        "fret.statusbar = {}",
        "fret.pack = {}",
        "fret.ui = {}",
        "fret.page = {}",
        "fret.secret = {}",
        "fret.json = {}",
        "---@class fret.c",
        "---@class fret.c.colors.statusbar.private",
        "---@field bg string Private statusbar background",
        "---@field position \"top\"|\"bottom\"|\"left\"|\"right\" Tab bar position",
        "---@type fret.c\nc = {}",
    ] {
        assert!(out.contains(needle), "missing '{needle}' in generated lua types");
    }
}

#[test]
fn plugin_security_and_spawn_guards() {
    let tmp = TempDirGuard::new("security-guards");
    let config_dir = tmp.path.join("config");
    let data_dir = tmp.path.join("data");
    fs::create_dir_all(&config_dir).unwrap();
    fs::create_dir_all(&data_dir).unwrap();

    // Git option injection rejected.
    assert!(git_install_plugin("--upload-pack=/bin/sh", &tmp.path.join("dest"), None).is_err());
    assert!(git_update_plugin(&tmp.path, Some("--upload-pack=/bin/sh")).is_err());

    // Internal URL guard blocks file:, data:, javascript:.
    for url in [
        "file:///tmp/x.html",
        "data:text/html,hi",
        "javascript:alert(1)",
        "about:settings",
        "fret://settings",
    ] {
        assert!(super::state::is_internal_url(url), "expected internal: {url}");
    }
    assert!(!super::state::is_internal_url("https://example.com/"));

    // Untrusted plugin cannot escape via getmetatable("").
    let plugin_dir = tmp.path.join("escape-plugin");
    fs::create_dir_all(plugin_dir.join("plugin")).unwrap();
    fs::write(
        plugin_dir.join("plugin/init.lua"),
        r#"
            assert(getmetatable("") == nil, "string metatable must be hidden")
            assert(string.dump == nil, "string.dump must stay hidden")
        "#,
    )
    .unwrap();
    let mut rt = LuaRuntime::new(LuaRuntimeConfig::new(config_dir, data_dir.clone())).unwrap();
    rt.eval_chunk(
        "config",
        &format!(
            "fret.pack.add({{ dir = {:?}, name = 'escape-plugin' }})",
            plugin_dir.display()
        ),
    )
    .unwrap();
    rt.load_eager_plugins().unwrap();

    // Path traversal in subdir / name / src rejected.
    assert!(
        rt.eval_chunk("t1", "fret.pack.add({ dir = '/tmp', subdir = '../etc' })")
            .is_err()
    );
    assert!(
        rt.eval_chunk("t2", "fret.pack.add({ dir = '/tmp', name = '../evil' })")
            .is_err()
    );
    assert!(
        rt.eval_chunk("t3", "fret.pack.add({ src = 'https://example.com/..' })")
            .is_err()
    );

    // Corrupt permissions and store files are not overwritten.
    let perm_path = data_dir.join("bad-perms.json");
    fs::write(&perm_path, "{broken").unwrap();
    let mut perms = super::sandbox::PermissionStore::load_or_default(perm_path.clone());
    assert!(perms.set_approved("demo", PluginPermissions::default()).is_err());
    assert_eq!(fs::read_to_string(&perm_path).unwrap(), "{broken");

    // Large stdin (>128 KiB) piped through `cat` does not deadlock.
    let (tx, rx) = std::sync::mpsc::channel();
    let big = "a".repeat(128 * 1024);
    super::spawn::spawn_background(1, vec!["cat".to_owned()], Some(big.clone()), None, BTreeMap::new(), tx);
    let super::spawn::AsyncCompletion::Spawn { result, .. } =
        rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap()
    else {
        panic!("expected Spawn completion");
    };
    assert_eq!(result.code, Some(0));
    assert_eq!(result.stdout.len(), big.len());
}
