# CurlForge

A lightweight native desktop application for Linux (Wayland-first) built with **Rust**, **GPUI**, and **GPUI Kit** for editing cURL commands, managing collections and variable profiles, storing secrets in the system keyring, and executing HTTP requests safely via the system `curl` binary.

## Status

**Stage 6 (current):** Complete UI/UX refinement & 13-theme system (`src/ui/theme.rs`, `src/ui/themes.rs`, `docs/design-system.md`, `docs/themes.md`, `docs/ui-ux-audit.md`), built on top of Stage 1–5: semantic light/dark theming covering UI + code editors + gutters + highlighters + diffs, native Wayland `System` appearance tracking, `Compact` / `Comfortable` / `Spacious` interface density, independent `11–22 px` editor font size, responsive dialog categories, SQLite schema v3 backward-compatible migration, missing-icon fixes (`Download`, `Puzzle`, `Monitor`), and hardened external adapter system.

See [docs/adapter-protocol.md](docs/adapter-protocol.md) for the adapter specification and [`examples/adapters/kv-example/`](examples/adapters/kv-example/) for a minimal runnable example.

Not yet implemented (out of scope for MVP):
- Adapter marketplace/auto-update/sandboxing, batch import, Postman/Bruno import, collection export, cloud sync, global environments, built-in AI, scheduled runs, charts, monitoring/alerts, structural XML diff, array key matching

## Current Features

- **Three-pane dark UI** (`Requests` | `Workspace` | `Variables`) with resizable, collapsible side panels and persisted sizes.
- **Layout switch** between:
  - **Vertical (default):** `Requests` | `Editor` above `Response` | `Variables`.
  - **Horizontal:** `Requests` | `Editor` + `Variables` (left) | `Response` (right).
  - Switching layouts preserves existing editors, selections, and Undo history.
- **Collections & requests (left panel):**
  - Create root collections, nested subfolders, and requests inside collections or at root.
  - Rename, duplicate (copies template, variables, profiles, and creates independent keyring entries), move via context menu (`Move to…`) or native Drag & Drop (including a Root drop bar, 600 ms hover auto-expand for collapsed collections, edge auto-scroll, `Escape` cancel, cycle and missing-target prevention), and delete (non-empty collections show confirmation with subfolder and request counts).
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
- **Response & History panel:**
  - Toggle **`Response | History`** in the existing response area (works in both vertical and horizontal layouts).
  - `Pretty`, `Tree` (virtualized), `Raw` (exact unmodified bytes), and `Headers`.
  - JSON parsing uses `serde_json` (`arbitrary_precision`) with key-order preservation, duplicate-key detection/preservation (warning banner shown), safe handling of objects containing `"$serde_json::private::Number"`, and nesting depth limit (`128`).
  - XML parsing uses `quick-xml` with UTF-8 BOM stripping, single-root enforcement, `xml:space="preserve"` / mixed-content handling, linear-time standard entity decoding, and **no DTD / external entity expansion**.
  - History list loads lightweight metadata lazily (separate from response bodies), supports filters (`All`, `Success`, `Errors`, `Pinned`) and optional profile filter, pinning, deletion, mass clear (keeping pinned by default with an explicit option to include pinned), snapshot inspection, and safe parameter restore (when restoring a snapshot with `Secret` variables, prompts **Keep current secrets** / **Clear secrets** / **Cancel**; warns when incompatible and offers **Restore as new request**; never auto-sends).
  - **Compare** loads only the two selected responses on a background thread and supports:
    - **Text Diff** (powered by `similar`, Formatted vs Raw toggle, unified diff copy).
    - **JSON Diff** (key order and whitespace ignored, arrays compared strictly by index, checked exact `i128`/`u128` decimal delta and percentage change with no `f64` fallback, `N/A` on zero base, raw values shown without delta on overflow, neutral direction colors).
    - Safety limits: **2 MiB** max per response, **25,000** text lines, **20,000** structural JSON diff entries.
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
- `$XDG_DATA_HOME/curlforge/history/<run_id>.body` (raw saved response bodies, directory mode `0700`, file mode `0600`)
- `$XDG_DATA_HOME/curlforge/adapters/<id>/` (installed external adapters, directory mode `0700`)

The data directory is created with mode `0700`, and the SQLite database file (plus `-wal`/`-shm` sidecars) and history body files are restricted to mode `0600`.
Database schema uses versioned sequential migrations inside transactions (`PRAGMA user_version = 3` + `schema_migrations`).
If a database has a newer schema version or is corrupted, CurlForge shows an error and **never** deletes the existing file automatically.

### History Retention, Privacy & Pruning

- Default limits (all active simultaneously, each editable or disableable in **`History & Storage`**):
  - **Max age:** `30` days
  - **Max runs per request:** `100`
  - **Max total size:** `500 MiB` (logical sum of saved body bytes + serialized metadata; does not measure physical SQLite file overhead)
- **Pinned runs** are never auto-deleted by age, count, or byte limits. They still count toward total usage. Before deleting any existing history on save, CurlForge checks whether the new run fits; if it exceeds the total limit or pinned runs occupy available space/slots, saving is skipped and existing history is kept untouched.
- Pruning runs only on startup, after saving a run, after changing limits, and after unpinning — no background polling timer.
- Orphaned `.body` / `.tmp-*` files are cleaned up on startup.
- **Privacy note:** `Secret` variable values and full `Resolved` commands are **never** stored in history. Known secret values from the launched request snapshot (raw and URL-encoded) are redacted in stored metadata (`final_url`, headers, `status_text`, `content_type`, diagnostics, and error messages), and known sensitive response headers (`Set-Cookie`, `Authorization`, `Cookie`, `X-API-Key`, etc.) are masked as `[REDACTED]`. Raw response bodies are stored byte-for-byte unmodified on disk (unencrypted, mode `0600`). Sensitive tokens pasted directly into templates or plain variables are stored as plain text.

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
| `Esc` | Close top overlay, modal, editor search, or return from History detail/diff |
| `Ctrl+Enter` | Send HTTP request (disabled while a modal or overlay is open) |
| `Ctrl+S` | Save pending changes immediately |
| `Ctrl+N` | Create a new request |
| `Ctrl+P` | Quick search saved requests (name & collection path) |
| `Ctrl+Shift+P` | Open command palette |
| `Ctrl+F` | Find in the active editor or response |
| `Ctrl+Shift+F` | Format cURL command (undoable) |
| `Ctrl+Shift+E` | Create variable from selection |
| `Ctrl+Shift+C` | Copy current view (`Template` or `Resolved`) |
| `Ctrl+B` | Toggle Requests panel |
| `Ctrl+Shift+B` | Toggle Variables panel |
| `Ctrl+Z` / `Ctrl+Shift+Z` / `Ctrl+Y` | Undo / Redo |
| `F2` | Rename active request |
| `F6` | Cycle focus between workspace panels |
| `Shift+F10` | Open contextual command actions |
| `Ctrl+,` | Open Settings (`Appearance`, `Keyboard shortcuts`, `History & Storage`, `About`) |

See [docs/design-system.md](docs/design-system.md) for the UI token, sizing, density, and focus-management specification, and [docs/themes.md](docs/themes.md) for the 13 built-in themes and attribution.

## Dependencies

- `gpui-kit` (`1.2.0`, Wayland-first, `x11` disabled by default)
- `rusqlite` (`0.44.0`, `bundled` SQLite — no system `sqlite3-devel` needed)
- `oo7` (`0.7.3`, `async-std` + `native_crypto` — already in `Cargo.lock` via `gpui-kit`, pure-Rust Secret Service client)
- `futures-lite` (`2.7.0` — already in `Cargo.lock`, drives `oo7` on the dedicated storage worker thread)
- `uuid` (`1.30.0`, `v4` — already in `Cargo.lock`, stable entity and `secret_ref` identifiers)
- `serde` (`1.0.230` — already in `Cargo.lock`, custom JSON visitor and history metadata serialization)
- `serde_json` (`1.0.157`, `arbitrary_precision` — already in `Cargo.lock`, strict RFC 8259 JSON parsing with exact numbers)
- `quick-xml` (`0.41.0` — already in `Cargo.lock`, safe streaming XML parsing with no DTD/external entities)
- `similar` (`2.7.0` — already in `Cargo.lock`, text diff and unified diff generation)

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
