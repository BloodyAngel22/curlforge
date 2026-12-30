# CurlForge

A lightweight native desktop application for Linux (Wayland-first) built with **Rust**, **GPUI**, and **GPUI Kit** for editing cURL commands, managing collections and variable profiles, storing secrets in the system keyring, and executing HTTP requests safely via the system `curl` binary.

## Status

**Stage 3.1 (current):** Local SQLite persistence, nested collections, per-request variable profiles, Secret Service keyring integration, revision-safe debounced autosave, per-request Retry, safe close/quit confirmation, compensating SQLite/keyring cleanup, and vertical/horizontal layout switching.

Not yet implemented (planned for later stages / deferred tech debt):
- Persistent execution history and saving HTTP responses on disk (Stage 4)
- Response comparison, external adapters, Postman/Bruno import, collection export, cloud sync, global environments
- Replacing the custom JSON/XML parsers with `serde_json` / `quick-xml` / `roxmltree` (approved technical debt, deferred from Stage 3)

## Current Features

- **Three-pane dark UI** (`Requests` | `Workspace` | `Variables`) with resizable, collapsible side panels and persisted sizes.
- **Layout switch** between:
  - **Vertical (default):** `Requests` | `Editor` above `Response` | `Variables`.
  - **Horizontal:** `Requests` | `Editor` + `Variables` (left) | `Response` (right).
  - Switching layouts preserves existing editors, selections, and Undo history.
- **Collections & requests (left panel):**
  - Create root collections, nested subfolders, and requests inside collections or at root.
  - Rename, duplicate (copies template, variables, profiles, and creates independent keyring entries), move via context menu (with cycle prevention), and delete (non-empty collections show confirmation with subfolder and request counts).
  - Expand/collapse collections (persisted) and live search across saved request names using a virtualized `uniform_list`.
  - First launch shows an empty workspace with no auto-created demo requests.
- **Variable profiles (right panel):**
  - Every request automatically gets a `Default` profile; all profiles share one cURL template and one set of variable definitions (keyed by stable UUID v4 `VariableId`).
  - Create empty profiles, duplicate profiles (with independent keyring entries), rename, delete (at least one profile must remain), and switch active profiles.
  - Renaming variables and Undo/Redo preserve values across **all** profiles.
  - Switching profiles updates inputs, `Resolved`, validation, and future requests without affecting an in-flight HTTP request snapshot.
- **Interactive cURL editor** powered by `gpui-kit` (`Editor` / `EditorState`):
  - Multi-line editing, paste, selection, line numbers, soft wrap, search (`Ctrl+F`), Undo/Redo (`Ctrl+Z` / `Ctrl+Shift+Z` / `Ctrl+Y`), and **`Format`** (`Ctrl+Shift+F`).
  - Context-aware JSON substitution distinguishes `"{{name}}"` (JSON string escaping) from bare `{{feed_id}}` (validated standalone JSON value).
- **Single-pipeline `PreparedRequest`:**
  - Both **Send** and copied **Resolved** come from the same parsed and validated `PreparedRequest` model.
  - `Resolved` always emits explicit `--url '<url>'` and rejects URLs starting with `'-'`.
  - Executes asynchronously via `curl -q --globoff --proto =http,https --proto-redir =http,https --config -` (secrets passed via stdin config, never via `sh -c` or argv).
  - **Minimum supported version: `curl 8.3.0`** (for `--write-out %output{...}`).
  - Enforces default timeouts (10 s connect / 60 s total) and a streaming **20 MiB** response body limit.
- **Response panel:** `Pretty`, `Tree` (virtualized), `Raw`, and `Headers` (in-memory only; HTTP responses are not persisted to disk).
- **Autosave & safe close:**
  - Text edits, variable values, and divider sizes autosave with a **400 ms debounce**.
  - Unsaved changes and save failures are tracked per `RequestId`, so **Retry** always saves every failed/pending request (never replacing request A with active request B) and `All changes saved` appears only when every request and workspace state is persisted.
  - Secret edits carry monotonic per-variable revisions so stale save acknowledgements or slow keyring loads never clear or overwrite newer user input.
  - Structural operations save immediately. Pending edits flush on request switch, profile switch, `Ctrl+S`, window close, and app quit.
  - Closing the window with unsaved changes runs a non-blocking flush first. On save failure, timeout, or session-only secrets (unavailable keyring), CurlForge shows **Retry**, **Cancel**, and **Quit without saving**.
  - Note: GPUI's `on_app_quit` hook is a final system callback where quitting cannot be cancelled (for example, external session shutdown). CurlForge has no `Ctrl+Q` shortcut or quit menu bypassing window close, and `on_app_quit` performs a bounded best-effort flush including edits newer than any in-flight save.
  - Status bar displays `Saving...`, `All changes saved`, `Saved (secrets in memory only)`, or `Save failed` (with a **Retry** button).

## Local Data Storage

CurlForge follows the XDG Base Directory Specification:

- `$XDG_DATA_HOME/curlforge/curlforge.sqlite3` (when `XDG_DATA_HOME` is set to an absolute path)
- `~/.local/share/curlforge/curlforge.sqlite3` (fallback)

The data directory is created with mode `0700`, and the SQLite database file (plus `-wal`/`-shm` sidecars) is restricted to mode `0600`.
Database schema uses versioned sequential migrations inside transactions (`PRAGMA user_version` + `schema_migrations`).
If a database has a newer schema version or is corrupted, CurlForge shows an error and **never** deletes the existing file automatically.

## Secret Storage

- `Secret` variable values are **never** written in plaintext to SQLite. SQLite stores only an opaque `secret_ref` key (`curlforge:secret:<uuid>`) with `plain_value = NULL`.
- Secrets are stored in the Linux system keyring over D-Bus `org.freedesktop.secrets` using `oo7::dbus::Service` (compatible with KDE Plasma `ksecretd` / KWallet6 and GNOME Keyring).
- Only the active profile's secrets for the currently opened request are loaded on startup (lazy loading). Sending a request is blocked while referenced secrets are still loading.
- Updating a `Secret` writes the new value under a fresh `secret_ref`, commits SQLite, and deletes the old keyring entry only **after** commit. If the SQLite transaction fails, the newly created keyring entry is deleted as a compensating action and the previous saved secret stays intact. (A hard process crash strictly between the SQLite commit and post-commit cleanup can still leave an orphaned keyring entry.)
- **If the system keyring is unavailable:** CurlForge continues working, keeps `Secret` values in memory for the current session only, shows a warning banner in the `Variables` panel, warns before closing the window, and **does not** fall back to plaintext in SQLite.
- Note: raw tokens pasted directly into a cURL template or stored in a `Text` variable are stored in SQLite as plain text. The database itself is not encrypted.

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `Ctrl+Enter` | Send HTTP request |
| `Ctrl+S` | Save pending changes immediately |
| `Ctrl+Shift+F` | Format cURL command (undoable) |
| `Ctrl+Shift+E` | Create variable from selection |
| `Ctrl+Shift+C` | Copy current view (`Template` or `Resolved`) |
| `Ctrl+N` | Create a new request |
| `Ctrl+B` | Toggle Requests panel |
| `Ctrl+Shift+B` | Toggle Variables panel |
| `Ctrl+F` | Find in the focused editor |
| `Ctrl+Z` / `Ctrl+Shift+Z` / `Ctrl+Y` | Undo / Redo |

## Dependencies

- `gpui-kit` (`1.2.0`, Wayland-first, `x11` disabled by default)
- `rusqlite` (`0.44.0`, `bundled` SQLite — no system `sqlite3-devel` needed)
- `oo7` (`0.7.3`, `async-std` + `native_crypto` — already in `Cargo.lock` via `gpui-kit`, pure-Rust Secret Service client)
- `futures-lite` (`2.7.0` — already in `Cargo.lock`, drives `oo7` on the dedicated storage worker thread)
- `uuid` (`1.30.0`, `v4` — already in `Cargo.lock`, stable entity and `secret_ref` identifiers)

## Build & Verify

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo build --locked
cargo build --release --locked
git diff --check
```

## System Dependencies (Linux / Wayland)

- Rust toolchain (`rustup`, stable — tested with `1.100.1`)
- System `curl` binary in `PATH`, **version `8.3.0` or newer** (tested with `curl 8.18.0`)
- Secret Service daemon (`ksecretd`/KWallet6 or `gnome-keyring-daemon`) for persistent `Secret` storage
- `wayland-devel`, `libxkbcommon-devel`, `vulkan-loader-devel`, `fontconfig-devel`, `freetype-devel`, `gcc`, `cmake`, `pkgconf`
