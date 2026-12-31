# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this repository is

Fret is a fork of the [Ladybird](https://github.com/LadybirdBrowser/ladybird) browser. The goal is to keep
Ladybird's engine and visual style, and rework the browser UI to be keyboard-driven and deeply customizable while staying as polished as Arc or Zen. Planned features:

- Vim-style modal keys built in, and every shortcut remappable
- Splits/panes and workspaces
- Opening almost any file type, not only web pages
- Toggleable ad blocker and dark mode
- A dotfile config directory, with Lua for complex scripting
- Connecting an AI subscription account to chat with and to drive the browser

Remotes and branches: `upstream` is Ladybird and `origin` is the public fork (`kjmcnamara1/fret`). `master`
mirrors `upstream/master` and never carries fork commits. All Fret work goes on `main`, which merges
`upstream/master` regularly. Nothing is renamed yet. Upstream changes daily, so keep fork work concentrated in the
UI layer and in new files rather than spread through the engine; that keeps the merges manageable.

New fork code follows upstream: C++/Qt for UI code, Rust for new self-contained components (such as the Lua
config engine or the AI client) where a clean boundary exists.

Several planned features already exist upstream and should be extended, not rebuilt:

- Content blocking: `ContentBlockerList` in `Libraries/LibWebView/Settings.h`, `Libraries/LibWebView/ContentBlocking.h`
- Force dark, global and per host: `enable_force_dark` / `force_dark_for_host` in `Libraries/LibWebView/Settings.h`
- PDF viewing through PDF.js (see "Resource files" in `Documentation/BuildInstructionsLadybird.md`)
- WebExtensions (`Libraries/LibWebView/Extension*`) and WebDriver (`Services/WebDriver`, `Documentation/WebDriver.md`),
  the likely base for AI browser control
- Shortcuts are Qt `QAction`/`QShortcut`s, mostly in `UI/Qt/ApplicationActions.cpp` and `UI/Qt/BrowserWindow.cpp`
- Settings persist as `Settings.json` in the profile's config directory (`Libraries/LibWebView/Application.cpp`)

## Commands

All builds go through `Meta/ladybird.py`. It configures CMake with a preset (`Release` by default; also `Debug`,
`Sanitizer`) into `Build/<preset>/` and builds third-party dependencies with vcpkg on the first run, which takes a
long time.

```sh
./Meta/ladybird.py run                         # build and launch the browser (Release)
BUILD_PRESET=Debug ./Meta/ladybird.py run      # Debug build
./Meta/ladybird.py run --no-build              # launch without rebuilding
./Meta/ladybird.py build                       # build only
./Meta/ladybird.py build --target TestUIQt     # build a single target
./Meta/ladybird.py test                        # all tests
./Meta/ladybird.py test LibWeb                 # tests matching a regex
./Meta/ladybird.py run test-web                # LibWeb test runner directly
./Meta/ladybird.py debug ladybird              # run under gdb
```

This machine has 14 GB of RAM; pass `-j` (for example `-j8`) if the link steps run out of memory.

Single tests:

```sh
Build/release/bin/TestUIQt --list              # LibTest executables list their cases
Build/release/bin/TestUIQt <case-pattern>      # run matching cases
Build/release/bin/TestUIQt --suite <Source>    # run one source file's suite (name without .cpp)
CTEST_OUTPUT_ON_FAILURE=1 ctest --preset Release -R <regex>
```

`test-web` and `test-js` need `LADYBIRD_SOURCE_DIR` set to the repository root. See `Documentation/Testing.md` for
Text, Layout, Ref and Screenshot test types and rebaselining.

Lint: `Meta/lint-ci.sh` runs everything; `Meta/Linters/lint_clang_format.py` formats C++. Rust is a Cargo workspace
(`Cargo.toml`, pinned toolchain in `rust-toolchain.toml`) built through CMake, with `rustfmt.toml` and `clippy.toml`.

## Architecture

Multi-process; read `Documentation/ProcessArchitecture.md` before touching process boundaries.

- **UI** (`UI/Qt/`) is the only process that talks to the window system. It draws the chrome and shows frames the
  Compositor presents, but never hosts a page's DOM or runs its JavaScript. It talks to **Hub** over
  `Services/Hub/HubServer.ipc` and `HubClient.ipc`. UI may wait on Hub; Hub never waits on UI.
- **Hub** coordinates the per-site helpers: **WebContent** (sandboxed renderer, one per site), **RequestServer**
  (networking), **ImageDecoder**, **Compositor**, and media, audio, camera and WebRTC servers under `Services/`.
- **LibWebView** (`Libraries/LibWebView/`) is the browser layer between the UI and the engine: settings, profiles,
  history, bookmarks, omnibox, extensions, content blocking, session history. Logic that is not Qt-specific belongs
  here, not in `UI/Qt/`.
- **LibWeb** / **LibJS** / **LibWasm** are the engine. Parts are being ported from C++ to Rust (crates live beside the
  C++ in `Libraries/*/Rust`).
- `AK/` is the core library (strings, containers, smart pointers); use it instead of the C++ standard library.
- The Qt UI is the only UI. Its look is defined in `UI/Qt/ChromeStyle.cpp`, `Theme.cpp` and `BrandColors.h`;
  `Documentation/UI/QuietDesign.md` is the design spec (metrics, typography, color, motion) for chrome changes.
  UI tests are in `Tests/UI/Qt` (`TestUIQt`, runs on the Qt offscreen platform).

## Conventions

- C++23 in project style (`Documentation/CodingStyle.md`, `Documentation/Patterns.md`, `Documentation/SmartPointers.md`);
  format with clang-format.
- Commits use [Conventional Commits](https://www.conventionalcommits.org/): `type(scope): description`
  (for example `feat(gpui): add tab group rename command`, `fix(ui): clamp workspace menu`, `docs: update changelog`).
  Types: `feat`, `fix`, `docs`, `refactor`, `chore`, `test`, `build`, `ci`, `perf`, `style`. No trailing period.
  (Upstream Ladybird uses `Category: Imperative description` enforced on upstream PRs by `Meta/lint-commit.sh`.)
- Maintain `CHANGELOG.md` in [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) format under `[Unreleased]` for
  notable changes, and roll entries into a dated version section when cutting a `vX.Y.Z` tag/release.
- User-facing strings, comments and logs: American English, technical tone, no contractions or humor.
- New LibWeb behavior gets a test in `Tests/LibWeb`.
