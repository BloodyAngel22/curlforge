# CurlForge

A lightweight native desktop application for Linux (Wayland-first) built with **Rust**, **GPUI**, and **GPUI Kit** for editing cURL commands and managing reusable variables.

## Status

**Stage 1 (current):** Application shell, interactive cURL editor, variable creation/editing/renaming, Template/Resolved preview, and safe clipboard copy.

Not yet implemented (planned for later stages): HTTP execution, SQLite persistence, profiles, request history, response comparison, and external adapters.

## Current Features

- **Three-pane dark UI** (`Requests` | `Workspace` | `Variables`) with resizable and collapsible side panels.
- **Layout switch** between stacked (`Editor` above `Response`) and side-by-side (`Editor` left of `Response`).
- **Interactive cURL editor** powered by `gpui-kit` (`Editor` / `EditorState`):
  - Multi-line editing, paste, selection, line numbers, soft wrap, search (`Ctrl+F`), and Undo/Redo (`Ctrl+Z` / `Ctrl+Shift+Z` / `Ctrl+Y`).
  - Custom syntax highlighting for cURL commands, flags, URLs, strings, escapes, comments, and `{{variable}}` placeholders.
- **Variable workflow**:
  - Select text in the editor, right-click, and choose **`Create variable…`** (or press `Ctrl+Shift+E`).
  - Name validation (`^[a-zA-Z_][a-zA-Z0-9_]*$`), duplicate detection with **Use existing** reuse option, and types: `Text`, `Number`, `Date`, `Secret` (masked input with show/hide toggle).
  - Atomic replacement of the selected range as a single Undo step.
  - Editing a variable value never mutates the underlying template.
  - Renaming a variable updates every `{{name}}` occurrence in one Undo step.
  - Variables temporarily removed by Undo remain in memory under **Unused (kept for Redo)** so Redo restores their type and value cleanly.
- **Template / Resolved views**:
  - `Template` stays editable; `Resolved` is read-only and updates live.
  - Context-aware POSIX shell escaping for single-quoted, double-quoted, and unquoted placeholders when copying.
  - `Copy` copies the active view (`Ctrl+Shift+C`).
  - `Send` is visibly disabled and reserved for Stage 2.

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `Ctrl+Shift+E` | Create variable from selection |
| `Ctrl+Shift+C` | Copy current view (`Template` or `Resolved`) |
| `Ctrl+N` | Create a new request |
| `Ctrl+B` | Toggle Requests panel |
| `Ctrl+Shift+B` | Toggle Variables panel |
| `Ctrl+F` | Find in the focused editor |
| `Ctrl+Z` / `Ctrl+Shift+Z` / `Ctrl+Y` | Undo / Redo |

## System Dependencies (Linux / Wayland)

On Fedora (tested on Fedora 44 with Wayland):

- Rust toolchain (`rustup`, stable — tested with `1.100.1`)
- `wayland-client` development files (`wayland-devel`)
- `libxkbcommon` development files (`libxkbcommon-devel`)
- Vulkan loader/headers (`vulkan-loader-devel`)
- `fontconfig` and `freetype` development files (`fontconfig-devel`, `freetype-devel`)
- `gcc`, `cmake`, and `pkgconf`

`gpui-kit` is configured without the default `x11` feature so `xkbcommon-x11` is not required on Wayland-only setups.

## Build & Run

```bash
cargo test
cargo build
cargo run
```

## Notes

- Shell escaping in `Resolved` is only for display and clipboard copy. When HTTP execution is added in Stage 2, requests must use structured arguments instead of `sh -c` or `bash -c`.
- All requests and variables are stored in memory during Stage 1.
