# CurlForge — Project Guidelines

- **Stack:** Rust (edition 2024), `gpui-kit` (`1.2.0`, Wayland-first, `x11` feature disabled by default in `Cargo.toml`). No Electron, Tauri, WebView, backend server, or Docker.
- **Separation of concerns:** Keep domain logic in `src/model/` completely independent from GPUI types. Keep UI code in `src/ui/`.
- **API accuracy:** Verify GPUI / GPUI Kit APIs against the exact locked crate sources in `Cargo.lock` instead of guessing signatures.
- **Security:** Never execute shell commands via `sh -c` or `bash -c`. Execute HTTP requests only via system `curl >= 8.3.0` (`-q --globoff --proto <effective> --proto-redir <effective> --config -`) from the single `PreparedRequest` pipeline (`src/model/prepared_request.rs`, `src/model/executor.rs`). Shell escaping in `src/model/template.rs` is strictly for display and copying `Resolved`.
- **Scope discipline:** Do not add placeholder fake API responses or dead buttons. Mark future-stage features as clearly disabled.
- **Verification:** Run `cargo test` and `cargo build` after changes. Report honestly what was and was not verified in a real GUI session.
