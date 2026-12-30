# CurlForge — Project Guidelines

- **Stack:** Rust (edition 2024), `gpui-kit` (`1.2.0`, Wayland-first, `x11` feature disabled by default in `Cargo.toml`). No Electron, Tauri, WebView, backend server, or Docker.
- **Separation of concerns:** Keep domain logic, SQLite storage (`rusqlite` bundled), Secret Service client (`oo7::dbus::Service`), and background storage worker in `src/model/` completely independent from GPUI types. Keep UI code in `src/ui/`.
- **API accuracy:** Verify GPUI / GPUI Kit APIs against the exact locked crate sources in `Cargo.lock` instead of guessing signatures.
- **Persistence & Secrets:**
  - Store SQLite DB at `$XDG_DATA_HOME/curlforge/curlforge.sqlite3` (fallback `~/.local/share/curlforge/curlforge.sqlite3`) with directory mode `0700` and file mode `0600`.
  - Never delete an existing database automatically on migration error, newer schema version, or corruption.
  - Never store `Secret` variable values in SQLite plaintext (`plain_value` must stay `NULL`). Use `SecretBackend` (`OsSecretBackend` in production, `MockSecretBackend` in tests). If the keyring is unavailable, keep secrets in memory only and warn the user.
  - Run SQLite writes and Secret Service calls on the dedicated `StorageWorker` thread (idle-sleeping `mpsc::recv()`), never blocking the UI thread or polling periodically.
  - Flush pending debounced edits (400 ms) before switching requests/profiles and on `Ctrl+S`. Track pending/failed saves per `RequestId` and secret edits/loads by monotonic revision so stale acks or loads never overwrite newer input. Never delete old keyring entries before the SQLite transaction commits, and compensate newly created keyring entries if SQLite fails. On window close with unsaved data or session-only secrets, flush asynchronously and offer Retry / Cancel / Quit without saving.
- **Security:** Never execute shell commands via `sh -c` or `bash -c`. Execute HTTP requests only via system `curl >= 8.3.0` (`-q --globoff --proto <effective> --proto-redir <effective> --config -`) from the single `PreparedRequest` pipeline (`src/model/prepared_request.rs`, `src/model/executor.rs`). Always emit explicit `--url` in `Resolved` and reject URLs starting with `'-'`. Shell escaping in `src/model/template.rs` is strictly for display and copying `Resolved`.
- **Technical debt:** Replacing custom JSON/XML parsers with `serde_json` / `quick-xml` / `roxmltree` is approved but deferred — do not mix it into unrelated stages.
- **Scope discipline:** Do not add placeholder fake API responses or dead buttons. Mark future-stage features as clearly disabled.
- **Verification:** Run `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo test --locked`, `cargo build --locked`, `cargo build --release --locked`, and `git diff --check` after changes. Report honestly what was and was not verified in a real GUI session.
