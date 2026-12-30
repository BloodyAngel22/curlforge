# CurlForge

A lightweight native desktop application for Linux (Wayland-first) built with **Rust**, **GPUI**, and **GPUI Kit** for editing cURL commands, managing reusable variables, and executing HTTP requests safely via the system `curl` binary.

## Status

**Stage 2 (current):** Static cURL parsing, formatting, context-aware variable substitution (including JSON strings vs standalone JSON values), safe HTTP execution via system `curl`, cancellation, and the `Response` panel (`Pretty`, `Tree`, `Raw`, `Headers`).

Not yet implemented (planned for later stages): SQLite persistence, collections/folders, variable profiles, persistent execution history, response comparison, and external adapters.

## Current Features

- **Three-pane dark UI** (`Requests` | `Workspace` | `Variables`) with resizable and collapsible side panels.
- **Layout switch** between stacked (`Editor` above `Response`) and side-by-side (`Editor` left of `Response`).
- **Interactive cURL editor** powered by `gpui-kit` (`Editor` / `EditorState`):
  - Multi-line editing, paste, selection, line numbers, soft wrap, search (`Ctrl+F`), and Undo/Redo (`Ctrl+Z` / `Ctrl+Shift+Z` / `Ctrl+Y`).
  - Custom syntax highlighting for cURL commands, flags, URLs, strings, escapes, comments, and `{{variable}}` placeholders.
  - **`Format` action** (`Ctrl+Shift+F`) converts long one-line commands into readable multi-line cURL as a single Undo step while leaving invalid commands untouched.
- **Variable workflow**:
  - Select text in the editor, right-click, and choose **`Create variable…`** (or press `Ctrl+Shift+E`).
  - Name validation (`^[a-zA-Z_][a-zA-Z0-9_]*$`), duplicate detection with **Use existing** reuse option, and types: `Text`, `Number`, `Date`, `Secret` (masked input with show/hide toggle).
  - Atomic replacement, renaming across all occurrences in one Undo step, and **Unused (kept for Redo)** retention.
  - Context-aware JSON substitution distinguishes `"{{name}}"` (JSON string escaping) from bare `{{feed_id}}` (validated standalone JSON value).
- **Single-pipeline `PreparedRequest`**:
  - Both **Send** and copied **Resolved** come from the same parsed and validated `PreparedRequest` model.
  - **`Send` / `Cancel`** (`Ctrl+Enter`) executes requests asynchronously via `curl -q --globoff --proto =http,https --proto-redir =http,https --config -` (secrets passed via stdin config, never via `sh -c` or argv).
  - Checks system `curl` version once per binary path (cached in memory on the worker thread). **Minimum supported version: `curl 8.3.0`** (needed for `--write-out %output{...}`).
  - Enforces default timeouts (10 s connect / 60 s total, honoring user `-m` / `--connect-timeout`) and a streaming **20 MiB** response body limit.
  - **`Resolved` equivalence:** `Resolved` includes all effective execution options (`-q` first, `--globoff`, `--proto '=http,https'`, `--proto-redir '=http,https'`, user args in original order, and default timeouts when omitted). Re-importing a copied `Resolved` command back into CurlForge is supported and idempotent.
  - **App-side only (not copied into `Resolved`):** the streaming **20 MiB** response size cap (`--max-filesize` + live reader limit), request cancellation, internal `--dump-header` / `--write-out %output{...}%{json}` buffers, and automatic progress suppression (`silent`/`show-error`).
  - Immutable request snapshot: editing or switching requests during execution never corrupts the in-flight request or mixes responses.
- **Response panel**:
  - Displays HTTP status badge, status text, elapsed time, body size, Content-Type, final URL, and redirect count.
  - **Pretty:** Background-formatted JSON / XML with lazy `Rope`-slice syntax highlighting, search, copy, and warnings when body doesn't match `Content-Type`.
  - **Tree:** Virtualized interactive tree (`uniform_list`) for JSON and XML with expand/collapse and per-node copy.
  - **Raw:** Unformatted body with search, copy, empty (`204`) and binary handling.
  - **Headers:** Preserves order and duplicate headers with per-value copy and copy all.
  - Clear non-destructive error states (DNS, connection, TLS, timeout, response too large, cancelled, missing `curl`, invalid template) keep the previous response visible.

## Supported cURL Arguments

`-X`/`--request`, `-H`/`--header`, `-d`/`--data`, `--data-raw`, `--data-binary`, `--data-urlencode`, `--json`, `-G`/`--get`, `-u`/`--user`, `-A`/`--user-agent`, `-b`/`--cookie` (inline `name=value` only), `-L`/`--location`, `--compressed`, `--connect-timeout`, `-m`/`--max-time`, `-s`/`--silent`, `-S`/`--show-error`, `-q`/`--disable`, `-g`/`--globoff`, `--proto` (strictly `=http`/`=https`/`=http,https`), `--proto-redir` (strictly `=http`/`=https`/`=http,https`), `--url`, and a single positional HTTP/HTTPS URL.

Unknown options, shell metacharacters outside quotes, `@file` reads, disk writes (`-o`, `-O`, `-D`, `-c`), uploads (`-T`, `-F`), `-K`/`--config`, `--next`, and `-k`/`--insecure` are rejected with clear diagnostics.

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `Ctrl+Enter` | Send HTTP request |
| `Ctrl+Shift+F` | Format cURL command (undoable) |
| `Ctrl+Shift+E` | Create variable from selection |
| `Ctrl+Shift+C` | Copy current view (`Template` or `Resolved`) |
| `Ctrl+N` | Create a new request |
| `Ctrl+B` | Toggle Requests panel |
| `Ctrl+Shift+B` | Toggle Variables panel |
| `Ctrl+F` | Find in the focused editor |
| `Ctrl+Z` / `Ctrl+Shift+Z` / `Ctrl+Y` | Undo / Redo |

## System Dependencies (Linux / Wayland)

- Rust toolchain (`rustup`, stable — tested with `1.100.1`)
- System `curl` binary in `PATH`, **version `8.3.0` or newer** (tested with `curl 8.18.0`)
- `wayland-devel`, `libxkbcommon-devel`, `vulkan-loader-devel`, `fontconfig-devel`, `freetype-devel`, `gcc`, `cmake`, `pkgconf`

## Build & Run

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo build --locked
cargo build --release --locked
cargo run
```

## Security Notes

- CurlForge never invokes `sh -c`, `bash -c`, `eval`, or any shell interpreter to run requests.
- `curl -q` disables `.curlrc`; `--globoff` disables URL globbing; `--proto` and `--proto-redir` restrict requests and redirects to HTTP/HTTPS.
- TLS verification stays enabled by default.
- Request configuration (including secrets) is sent over stdin `--config -` instead of argv or temp files. Temporary `0600` buffers in a `0700` directory hold only response headers/metrics and are deleted on drop.
- Secret values are redacted from error messages and `Debug` output.
- All requests, variables, and last responses are stored in memory only.
