# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.2] - 2027-01-01

### Added
- Exposed `view_toggle_picture_in_picture` on Hub IPC (backed by `WebContentServer::toggle_picture_in_picture` and `Page::toggle_picture_in_picture` with smart video scoring and tab-wide open-window lookup), added a Picture-in-Picture toggle button to default `<video controls>`, wired `BrowserCommand::PipToggle` (`gP` / `:pip-toggle`), and added full floating Picture-in-Picture window support in `UI/Gpui` (`app_id: "fret-pip"`, `title: "Picture-in-Picture"`, hover media controls, keyboard shortcuts, smart drag-to-move via `view_finish_handling_mouse_event`, edge resizing with aspect-ratio clamping, saved window size in `pip_state.json`, tab `PiP` indicator, explicit `PipEvent::Hide`, and `pip.auto_on_tab_switch`).
- MPRIS v2.2 D-Bus media controls (`org.mpris.MediaPlayer2` / `org.mpris.MediaPlayer2.Player`) backed by Hub media session updates and actions (`media_session_update` / `media_session_action`), including metadata, extrapolated position, seek/jump signals, playback rate, artwork (`mpris:artUrl`), and `Raise`/`Quit`.
- Favicons (cached images, `about:` SVG icons, unloaded grayscale, and monogram fallbacks) on completion rows in the tab-select menu (`T`).
- Session favicon persistence (`<sessions_dir>/favicons/<hash>.bgra`, downscaled to at most 64x64) and startup restoration of tab titles, URLs, pinned state, active tab, and favicons before pages load.
- Wired `session.lazy_restore` so inactive restored tabs stay unloaded (italic, muted, grayscale favicon) and defer loading until selected or reloaded; removed `session.lazy_restore` from `NO_EFFECT_YET`.
- Added `:tab-give` and `:tab-take` commands with live cross-window tab transfer and completions.
- Added `:version` command to open `about:version`.
- Added `tabs.widgets` setting (default: `pinned`, `tabs`, `new_tab`, `collapse`, `workspaces`), `statusbar.progress_height`, and `statusbar.hide_inactive_nav`.
- Added `ladybird-hub` auto-discovery and formatted Ladybird flags in `fret --help`.
- Added private-window purple theme tinting (`ResolvedTheme::with_private_tint`) across chrome surfaces and menus.
- Added Brave-style continuous tab group bars with cached SVG chevrons in both expanded and collapsed vertical sidebars, animated expand/collapse transition with a centered pinned toggle button, horizontal workspace scrolling with overflow edge indicators, right-edge title fade with index/close overlay, and rounded single-pane content and split-pane corners.
- Added statusbar loading bar along the inner edge, clickable adblock toggle pill, refresh button, and red-hover window close button.

### Changed
- Renamed crate, installed binary, and desktop entry from `fret_gpui` / `fret-gpui.desktop` to `fret` / `fret.desktop`, and reorganized `mise.toml` so GPUI tasks hold primary names and engine tasks are namespaced under `engine:`.
- Made `statusbar.widgets` drive the full left-to-right statusbar layout (default: `["mode", "url", "keypress", "search_match", "history", "refresh", "block", "extensions", "close"]`) and styled `search_match` as a tinted pill chip.
- Removed quickmarks in favor of named bookmarks (`b`, `B`, `m`) and removed the floating bottom-left link-hover bubble overlay.
- Changed default `tabs.title.format` to `"{current_title}"` and reduced vertical tab bar horizontal padding.
- Remapped Normal mode `cm` -> `tm`, `tB` -> `E`, `pp` -> `p`, `pP` -> `P`, `u` -> `tab-unload` (count-aware, following `tabs.select_on_remove`), and `D` -> `tab-undo` (count-aware).
- Supported count prefixes for `J`/`K`/`j`/`k` in tab bar focus mode and moved multi-selected tabs together as a block.
- Sorted which-key popup continuations case-insensitively with lowercase before uppercase.
- Moved collapsed tab bar tab index `#` to top-right and audio/mute indicator to bottom-right with extra spacing from the favicon.
- Moving a tab onto a tab in an expanded group now joins it into that group at its landing position; moving onto a collapsed group lands outside it so groups do not contain ungrouped tabs.
- Moving a grouped tab past ungrouped tabs now absorbs any ungrouped tabs caught inside the group, allowing the group to be resized by moving its boundary tabs.
- Removing a tab (or selection) from a group with `f` or `U` now places the removed tab(s) right after their group's last remaining member.
- Pressing `f` in the tab bar on a tab or selection where all tabs are already grouped toggles them out of their group(s); pressing `f` on a group header ungroups the group and leaves its tabs selected.
- Extracted built-in `about:` page rendering and request handling from `UI/Gpui/src/ui/fret.rs` into `UI/Gpui/src/ui/fret/builtin_pages.rs`.
- Removed unused `UI/Gpui/src/ui/toolbar.rs` and `_unused_json_helper` in `UI/Gpui/src/lua_rt/pack.rs`.
- Surfaced warning status messages for unimplemented Lua actions (`fret.answer_fileselect`, `fret.ui.page`, `fret.ui.css`, `fret.page.css`).
- Replaced `/tmp` fallback loading for `bookmarks/urls` with explicit startup errors.

### Fixed
- Fixed crash when expanding the vertical tab bar by replacing `window.request_animation_frame()` with `window.on_next_frame(...)`.
- Persisted tab groups (`groups` and `group_id`) and tab mute state (`muted`) across session save/restore (with multi-window group ID remapping) and saved the session before draining panes in `close_window()`.
- Fixed `search_match` widget to read Vim `/` and `?` search state with 1-based match indices.
- Fixed `:tab-bar-toggle` with `tabs.show = "multiple"` to toggle based on current rendered visibility.
- Fixed local set mark (`` ` ``) and jump mark (`'` / `''`) to read and restore viewport scroll position via a fresh accessibility tree without reloading same-URL pages.
- Fixed `:theme` refreshing `about:settings`, themed page context menus and active workspace/tab accent colors, styled `about:settings` radio inputs with theme accent, cleaned up color swatch borders, and fixed the Confirm button in workspace/tab-group input dialogs.
- Scoped `:tab-select` (`T`), `TabSelect`, and tab-select favicon lookup to the active workspace's tab numbering.
- Prevented `fret.spawn` deadlocks on large stdin by writing stdin and reading stderr concurrently, with a 16 MiB output cap.
- Prevented silent overwrite of corrupt `Bookmarks.json`, `plugin-permissions.json`, `fret.store`, and `fret-pack-lock.json` files.
- Switched `searchengines` writes to `write_atomic`.
- Guarded `Ctrl-9` (`SelectTab(9)`) against empty tab lists.
- Corrected `ConfigPaths.pack_lock_json` / `--paths` to report `<data_dir>/fret-pack-lock.json`.
- Fixed `History::remove_site` to run in a single transaction and delete matching `OmniboxEngagements` rows, and fixed IPv6 port stripping in `history::host()`.
- Cached grayscale `RenderImage`s for unloaded tab favicons and checked only file prefixes when validating filter-list and uBlock Origin downloads.

### Security
- Prevented `git` option injection in plugin install/update and `curl` option injection / HTTPS downgrade in adblock and uBlock Origin downloads.
- Validated plugin `name`, repository name, `subdir`, and store plugin name to prevent path traversal.
- Hid the shared Lua string metatable from untrusted plugins to block access to global `string` / `string.dump`.
- Blocked `file:`, `data:`, and `javascript:` schemes in `is_internal_url` for plugin `pages` permissions.
- Pinned `aur.archlinux.org`'s Ed25519 SSH host key fingerprint and validated `inputs.version` in AUR publish workflows.

## [0.2.1] - 2026-12-31

### Added
- Desktop entry (`UI/Gpui/fret-gpui.desktop`) and icon installation/removal in `gpui:install` and `gpui:uninstall`.

### Fixed
- Persisted the default Hub profile in `<data_dir>/profile` (`~/.local/share/fret/profile`) instead of passing `--temporary-profile`, preserving cookies and logins across restarts.
- Applied active theme colors (`field_bg`, `text`, `muted`, `completion_selected_bg`, `accent`) to `TextField` inputs in the command palette and prompt overlays.
- Used the full `~/.local/bin/fret_gpui` path and `StartupNotify=false` in `fret-gpui.desktop` so GUI launchers start Fret reliably.

## [0.2.0] - 2026-12-31

### Added
- Overlay rendering for hidden tab bars when revealed via `tabs.show = "switching"` (hover, tab switching, or focus) so page content does not shift.
- `tabs.island` option to render the `tabs.show = "switching"` overlay tab bar as a compact bubble sized to its contents with concave S-curve outer fillets and rounded inner corners.
- Inline focused tab preview card placement beside the tab bar island across all four tab positions.

### Changed
- Consolidated tab bar autoshow into `tabs.show = "switching"` (triggered by mouse hover within `tabs.show_edge_px`, tab switching with `J`/`K`/`TabNext`/`TabPrev`/`TabFocus`, and tab bar focus) using `tabs.show_switching_delay`.
- Removed `tabs.autoshow` and `tabs.autoshow_hide_delay_ms`, renamed `tabs.autoshow_edge_px` to `tabs.show_edge_px`, and renamed `tabs.autoshow_island` to `tabs.island`.
- Updated `tb` (`tab-bar-toggle`) to toggle between docked-visible and the configured `tabs.show` behavior (or visible/hidden when `tabs.show = "always"`).
- Updated tab bar focus key handling to fall back to main-window keymaps (including `Ctrl-*`, `Alt-*`, `Super/Cmd-*`, and multi-key chords like `w*`/`t*`) whenever a key is not explicitly overridden for tab bar focus.
- Scoped `about:settings` fuzzy search and match highlighting strictly to setting names.

### Fixed
- Fixed focused tab preview card positioning when `tabs.island` is enabled.
- Fixed switching tabs with `J`/`K` failing to reveal the hidden overlay tab bar for `tabs.show_switching_delay`.

## [0.1.0] - 2026-12-31

### Added
- GPUI browser frontend in `UI/Gpui` connected to Ladybird's Hub IPC.
- Vim-style modal input engine, remappable per-mode keymaps, counts, marks, macros, and `:` command bar with fzf-style fuzzy completion.
- Split panes, vertical/horizontal tab bars with edge-hover autoshow, pinned tabs with retained indices, workspaces, collapsible tab groups, and tab unloading (manual and idle auto-unload).
- Workspace and tab group customization with icon/color pickers, rename prompts, drag-and-drop reordering with insertion indicators, and clamped context menus.
- Built-in `about:settings` (with color swatches/pickers, section icons, scroll-spy TOC, and fuzzy match highlighting), `about:keymaps` (inline add/remove), `about:history`, `about:bookmarks`, `about:downloads`, `about:plugins`, and `about:messages`.
- Embedded Lua 5.4 runtime (`fret.*` API), sandboxed plugin system loading `plugin.toml` manifests, and TOML configuration with per-domain overrides.
- Default `fret` and `fret-light` themes derived from the soundhole F-chord icon, plus monochrome glyph asset.
- `WebContent` `"blur"` accessibility action so leaving Insert mode clears page input focus.
- Developer `mise.toml` tasks (`deps:check`, `gpui:*`, `upstream:sync`), AUR packaging PKGBUILDs/workflows, and nightly upstream sync workflow.
- Project `TODO.md` checklist.

### Changed
- Renamed project from Coccinel to Fret and rewrote `README.md` for Fret.
- Renamed Lua global API from `rt.*` (and removed `hb`) to `fret.*`, switched plugin manifests to `plugin.toml` only, renamed lockfile to `fret-pack-lock.json`, and renamed internal `riptide` modules/symbols to `fret`.
- Changed default dark mode toggle keymaps from `gd`/`gD` to `td`/`tD`.
- Changed tab bar focus keymaps to unload on `u`, ungroup on `U`, rename tab groups on `R`, and apply actions (reload, close, pin, mute, unload, move) across all tabs when a tab group header is focused.
- Scoped tab numbering and navigation to the active workspace so new workspaces start at tab index 1.
- Updated `wr` to open the workspace rename prompt; blank workspace rename resets to the default name (`Default`, `Workspace <n>`).
- Updated tab bar clicks so empty bar clicks enter tab bar focus mode without locking up keybinds, and Shift+left-click selects a contiguous range of tabs for batch operations.

### Fixed
- Resolved CSS generic font families (such as `sans-serif`) via `fc-match` so GPUI applies italic and weight styles on Linux (including italicized unloaded tab titles).
- Synced `UI/Gpui` Hub IPC codecs and senders with upstream Ladybird.
- Clamped workspace, tab group, and tab context menus and pickers within the window viewport.
- Preserved splits when closing tabs and kept every workspace populated with at least one tab following `tabs.last_close`.

[Unreleased]: https://github.com/kjmcnamara1/fret/compare/v0.2.2...HEAD
[0.2.2]: https://github.com/kjmcnamara1/fret/compare/v0.2.1...v0.2.2
[0.2.1]: https://github.com/kjmcnamara1/fret/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/kjmcnamara1/fret/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/kjmcnamara1/fret/releases/tag/v0.1.0
