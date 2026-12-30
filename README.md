<p align="center">
  <img src="UI/Icons/fret.svg" width="96" height="96" alt="Fret icon" />
</p>

<h1 align="center">Fret</h1>

<p align="center">
  A keyboard-driven, customizable web browser built on the <a href="https://github.com/LadybirdBrowser/ladybird">Ladybird</a> engine.
</p>

Fret keeps Ladybird's multi-process, standards-based web engine and pairs it with a custom Rust/GPUI browser shell in [`UI/Gpui/`](UI/Gpui/) focused on modal keyboard control, scriptable configuration, and fast everyday browsing. The upstream Qt UI remains in [`UI/Qt/`](UI/Qt/) alongside it.

> [!IMPORTANT]
> Both Fret and the underlying Ladybird engine are alpha software. Expect occasional broken sites, missing features, and crashes.

## Highlights

- **Modal, keyboard-first UI**: Vim-style keymaps, command palette, completions, marks, macros, link hints, and customizable shortcuts (`UI/Gpui/src/modal/`, `UI/Gpui/src/page_bridge/`).
- **Scriptable config**: TOML configuration with hot reload, themes, search engine rules, session persistence, and an embedded Lua 5.4 runtime (`UI/Gpui/src/config/`, `UI/Gpui/src/lua_rt/`).
- **Modern browser chrome**: Tabs, split panes, tab focus mode, omnibox, inspector/devtools, extensions and extension popups, content blocking (including YouTube shield), and per-site dark mode (`UI/Gpui/src/ui/`).
- **Multi-process engine**: Sandboxed per-site `WebContent` renderers plus separate `Hub`, `RequestServer`, `ImageDecoder`, `Compositor`, and media processes inherited from Ladybird (`LibWeb`, `LibJS`, `LibWasm`, `LibGfx`, `LibMedia`, `LibIPC`). See [`Documentation/ProcessArchitecture.md`](Documentation/ProcessArchitecture.md).

## Icons

- Primary icon: [`UI/Icons/fret.svg`](UI/Icons/fret.svg) (and PNGs in [`UI/Icons/`](UI/Icons/) and [`UI/Icons/macos/`](UI/Icons/macos/))
- Dark and private variants: [`UI/Icons/fret-dark.png`](UI/Icons/fret-dark.png), [`UI/Icons/fret-private.png`](UI/Icons/fret-private.png)
- Monochrome Nerd Font glyph (single-color `nonzero` vector path, no clips or masks): [`UI/Icons/fret-mono.svg`](UI/Icons/fret-mono.svg)

## Building and running

System libraries and compilers follow Ladybird's prerequisites; see [`Documentation/BuildInstructionsLadybird.md`](Documentation/BuildInstructionsLadybird.md).

This repository defines development tasks in [`mise.toml`](mise.toml):

```sh
# 1. Build the Ladybird engine (provides the Hub process and bindings headers)
mise run build

# 2. Build and run the GPUI browser
mise run gpui:run

# Run GPUI checks (fmt, clippy, unit tests)
mise run gpui:ci

# Build and run the upstream Qt UI instead
mise run run

# Run engine tests
mise run test
```

If you are on Arch Linux, AUR packaging templates live in [`packaging/aur/`](packaging/aur/README.md) (`fret`, `fret-bin`, and `fret-git`).

Note: `UI/Gpui` is its own Cargo workspace so it can track stable Rust independently of the toolchain pinned by the engine in `rust-toolchain.toml`. Set `FRET_BUILD` in `mise.local.toml` if your engine build directory lives elsewhere (defaults to `Build/release`).

## Repository layout

| Path | Description |
| --- | --- |
| `UI/Gpui/` | Fret's Rust/GPUI browser UI (modal engine, Lua runtime, config, Hub IPC client) |
| `UI/Qt/` | Upstream Ladybird Qt UI (still built by `Meta/ladybird.py`) |
| `UI/Icons/` | Fret app icons, macOS Icon Composer assets, monochrome glyph, and design mockups |
| `Libraries/` | Engine libraries (`LibWeb`, `LibJS`, `LibWasm`, `LibWebView`, `LibIPC`, etc.) |
| `Services/` | Multi-process services (`Hub`, `WebContent`, `RequestServer`, `Compositor`, etc.) |
| `packaging/aur/` | PKGBUILD templates and publishing docs for Arch Linux |
| `Documentation/` | Engine architecture, build, coding style, and testing docs |

## Syncing with upstream Ladybird

Fret keeps fork work separated from upstream:

- `master` mirrors `LadybirdBrowser/ladybird`'s `master` branch and never carries fork commits.
- `main` holds Fret commits and merges `master` with regular merge commits (not squash or rebase).

Automated daily sync runs via [`.github/workflows/sync-upstream.yml`](.github/workflows/sync-upstream.yml) (requires a `SYNC_TOKEN` repository secret with `Contents`, `Workflows`, and `Pull requests` read/write access because upstream commits modify `.github/workflows/`).

To sync or resolve merge conflicts locally:

```sh
mise run upstream:sync
```

## Documentation

Engine and contributor documentation is in [`Documentation/`](Documentation/).

## Credits & License

Fret is a fork of [Ladybird](https://ladybird.org) (and core libraries inherited from SerenityOS). Licensed under the 2-clause BSD license — see [`LICENSE`](LICENSE).
