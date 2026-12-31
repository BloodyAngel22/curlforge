# Changelog

All notable changes to CurlForge will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.0] - Unreleased

First public release of CurlForge — a native cURL workspace for Linux.

### Added
- Native Wayland-first desktop interface built with Rust, GPUI, and GPUI Kit.
- **Request Engine** branding icon (`assets/branding/`), Wayland `app_id` (`io.github.bloodyangel22.curlforge`), desktop entry, AppStream metadata, and user-level `install.sh` / `uninstall.sh` scripts.
- Interactive cURL editor with `Template` and `Resolved` views, syntax highlighting, search, Undo/Redo, and undoable auto-formatting (`Ctrl+Shift+F`).
- Typed variables (`Text`, `Number`, `Date`, `Secret`) with word-boundary sensitive-name detection, context-aware JSON substitution, and per-request variable profiles.
- System keyring secret storage via Freedesktop Secret Service (`oo7` D-Bus), with session-only in-memory fallback when the keyring is unavailable.
- Safe HTTP execution via system `curl >= 8.3.0` (`--config -`, no shell invocation), cancellation, timeouts, and a `20 MiB` streaming body limit.
- Response viewer supporting `Pretty`, virtualized `Tree`, unmodified `Raw` bytes, and `Headers`, using strict `serde_json` (`arbitrary_precision`) and safe `quick-xml` (no DTD / external entities).
- Persistent execution history (SQLite metadata + `0600` raw body files) with configurable retention limits, pinning, safe snapshot restoration, `Text Diff`, and exact decimal `JSON Diff`.
- Nested collections, live sidebar search, `Quick Search` (`Ctrl+P`), and native Drag & Drop with auto-expand, edge auto-scroll, and `Escape` cancellation.
- Domain-agnostic external adapter system (Protocol v1 JSON over `stdin`/`stdout`) with atomic install, symlink rejection, process-group limits, and runnable Python and Go examples (`examples/adapters/python/`, `examples/adapters/go/`).
- 13 built-in color themes (7 Dark, 6 Light) meeting WCAG 2.2 AA contrast targets, native Wayland `System` appearance tracking, 3 interface densities, configurable editor font size (`11–22 px`), and Vertical/Horizontal layouts.
- Manual release packaging scripts for Linux `.tar.gz` archive and AppImage, plus SHA-256 checksums.
- Public English and Russian READMEs, user documentation, security guide, adapter guides, and local demo server fixtures.

### Fixed
- Made `move_request` and `move_collection` fully asynchronous via `StorageWorker` polling so slow storage can no longer block the UI or cause UI/SQLite divergence on timeout.
