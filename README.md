<div align="center">
  <img src="assets/branding/curlforge.svg" alt="CurlForge logo" width="88" height="88" />
  <h1>CurlForge</h1>
  <p><strong>A native cURL workspace for Linux.</strong></p>
  <p>
    <a href="#installation">Installation</a> ·
    <a href="#quick-start">Quick Start</a> ·
    <a href="#external-adapters">Adapters</a> ·
    <a href="docs/user-guide.md">User Guide</a> ·
    <a href="README.ru.md">Русский</a>
  </p>
  <p>
    <img alt="Version" src="https://img.shields.io/badge/version-0.1.0-76B9FF?style=flat-square" />
    <img alt="Platform" src="https://img.shields.io/badge/platform-Linux%20%7C%20Wayland-202630?style=flat-square" />
    <img alt="License" src="https://img.shields.io/badge/license-MIT-F3AC62?style=flat-square" />
  </p>
</div>

<p align="center">
  <img src="assets/demos/quick-start.gif" alt="CurlForge Quick Start: create request, paste cURL, format, send, and inspect JSON response" width="900" />
</p>

> CurlForge is a local Linux desktop application built with **Rust**, **GPUI**, and **GPUI Kit** for editing cURL commands, organizing variable profiles, storing secrets in your system keyring, running requests via the system `curl` binary, inspecting responses, and comparing runs over time.

## Why CurlForge?

If you already work with cURL commands from documentation, tickets, or logs, CurlForge lets you keep working with **real cURL** instead of rebuilding every request inside a complex collection platform:

- Paste an existing command, format it cleanly, and turn repeated or sensitive parts into typed variables.
- Keep separate value sets (**profiles**) for one shared request template.
- Keep **Template** and **Resolved** backed by one validated request pipeline — no shell execution (`sh -c`).
- Convert custom configuration formats into cURL templates using standalone **external adapters**.
- Store data locally in SQLite and secrets in the Linux system keyring, with no account, cloud sync, or telemetry.

CurlForge focuses on cURL workflows and does not try to replace every feature of Postman.

## Features

- **Native Linux UI (Wayland-first):** Built with Rust, GPUI, and GPUI Kit — no Electron, WebView, or local backend server.
- **cURL Editor (`Template` / `Resolved`):** Multi-line editing, syntax highlighting, line numbers, search (`Ctrl+F`), Undo/Redo, and undoable auto-formatting (`Ctrl+Shift+F`).
- **Variables & Profiles:** `Text`, `Number`, `Date`, and `Secret` variables with context-aware JSON substitution (`"{{name}}"` vs. bare `{{resourceId}}`) and per-request profiles.
- **System Keyring Secrets:** `Secret` values are stored via Freedesktop Secret Service (`ksecretd`/KWallet6 or GNOME Keyring), never written as plaintext in SQLite. If the keyring is unavailable, secrets stay in memory only with a warning.
- **Safe HTTP Execution:** Invokes the system `curl >= 8.3.0` binary directly (`-q --globoff --proto =http,https --proto-redir =http,https --config -`), with cancellation, default timeouts (`10 s` connect / `60 s` total), and a `20 MiB` streaming body limit.
- **Response Viewer:** `Pretty`, virtualized `Tree`, exact unmodified `Raw` bytes, and `Headers`, using strict `serde_json` (`arbitrary_precision`) and safe `quick-xml` (no DTD / external entity expansion).
- **Persistent History & Diff:** SQLite execution history with retention limits (`30 days`, `100 runs/request`, `500 MiB` logical size), pinning, safe snapshot restore, **Text Diff** (`similar`), and exact decimal **JSON Diff** (no `f64` fallback).
- **Collections & Drag & Drop:** Nested collections, live search, `Quick Search` (`Ctrl+P`), and native Drag & Drop with auto-expand, edge auto-scroll, and `Escape` cancel.
- **External Adapters (Protocol v1):** Standalone JSON-over-`stdin`/`stdout` programs in any language that convert custom formats into a cURL template and typed variables.
- **Appearance & Keyboard Navigation:** 13 built-in themes (7 Dark, 6 Light), Wayland `System` mode tracking, `Compact` / `Comfortable` / `Spacious` density, `11–22 px` editor font size, Vertical/Horizontal layouts, and Command Palette (`Ctrl+Shift+P`).

## Installation

Release files (`v0.1.0` once published) are distributed via **[GitHub Releases](https://github.com/BloodyAngel22/curlforge/releases)**:

- `curlforge-0.1.0-linux-x86_64.tar.gz` — prebuilt Linux archive with user-level installer
- `CurlForge-0.1.0-x86_64.AppImage` — standalone AppImage bundle
- `SHA256SUMS` — SHA-256 checksums for verifying downloads

> **Compatibility:** Prebuilt `v0.1.0` binaries are compiled on **Ubuntu 24.04 LTS** and require **`glibc >= 2.39`** and system **`curl >= 8.3.0`**. On older distributions, build from source. Full guide: [docs/installation.md](docs/installation.md).

### 1. Prebuilt Linux Archive (`.tar.gz`)

```bash
tar -xzf curlforge-0.1.0-linux-x86_64.tar.gz
cd curlforge-0.1.0-linux-x86_64
./install.sh
```

Installs to `~/.local/bin` and `$XDG_DATA_HOME` without `sudo`. Remove anytime with `./uninstall.sh` (preserves user data and keyring secrets).

### 2. AppImage

```bash
chmod +x CurlForge-0.1.0-x86_64.AppImage
./CurlForge-0.1.0-x86_64.AppImage
```

Without FUSE: `./CurlForge-0.1.0-x86_64.AppImage --appimage-extract && ./squashfs-root/AppRun`.

### 3. Build from Source

Requires Rust **`>= 1.95`** (tested with `1.100.1`), system `curl >= 8.3.0`, and native GUI libraries (`wayland`, `libxkbcommon`, `vulkan`, `fontconfig`, `freetype`, `cmake`, `pkg-config`). See [docs/installation.md](docs/installation.md) for Fedora, Ubuntu/Debian, and Arch Linux packages.

```bash
git clone https://github.com/BloodyAngel22/curlforge.git
cd curlforge
cargo build --release --locked
./target/release/curlforge
```

## Quick Start

### Option A: Public Test API (verified)

1. Press `Ctrl+N` (or click **+**) to create a request.
2. Paste:
   ```bash
   curl -X GET 'https://httpbin.org/get?status=paid&limit=5' -H 'Accept: application/json'
   ```
3. Press `Ctrl+Shift+F` to format it cleanly.
4. Select `paid`, press `Ctrl+Shift+E`, and turn it into a variable.
5. Press `Ctrl+Enter` (or click **Send**) to receive a live `200 OK` JSON response.

### Option B: Fully Local Demo Server

Start the included synthetic demo server (Python stdlib only, no external internet required):

```bash
python3 examples/demo/server.py --port 8787
```

Then paste and run in CurlForge:

```bash
curl -X GET 'http://127.0.0.1:8787/v1/orders?status=paid&limit=3' -H 'Accept: application/json'
```

## Variables and Profiles

Each request stores one template and one set of variable definitions shared across profiles (such as `Staging` and `Production`).

- **`Text`**, **`Number`**, and **`Date`** values are validated before execution and stored per profile.
- **`Secret`** values live in your Linux system keyring (`curlforge:secret:<uuid>`) and are excluded from SQLite plaintext and execution history.
- Switching profiles updates **Variables** and **Resolved** immediately without affecting an already-running HTTP request.

<p align="center">
  <img src="assets/demos/variables-profiles.gif" alt="Variables and profiles switching between Staging and Production with Resolved preview" width="900" />
</p>

## External Adapters

External adapters let you turn any custom source format (such as an internal JSON config or key-value export) into a CurlForge request template:

```text
Custom source data → External adapter (stdin/stdout JSON) → cURL template + variables → CurlForge
```

Open **Adapters** in the bottom-left sidebar (or `Ctrl+Shift+P` → **Manage adapters**) to install an adapter. Open **Import request** to paste source data, click **Convert**, review the formatted cURL and detected variables (with secrets masked), and click **Import request**.

Ready-to-run examples (stdlib only):

- **Python (JSON config):** [`examples/adapters/python/`](examples/adapters/python/)
- **Go (JSON config):** [`examples/adapters/go/`](examples/adapters/go/)
- **Python (`key=value` text):** [`examples/adapters/kv-example/`](examples/adapters/kv-example/)

<p align="center">
  <img src="assets/demos/adapter-import.gif" alt="External adapter import workflow: open Adapters, paste JSON config, Convert, inspect masked secret variable, Import, and Send" width="900" />
</p>

See [Adapter Development Guide](docs/adapter-development.md) and [Adapter Protocol v1](docs/adapter-protocol.md) to build your own.

## Request History and Response Comparison

Toggle **`Response | History`** in the response area to view previous runs, filter by status or profile, pin important runs, restore a previous snapshot safely, or compare two runs using **Text Diff** or exact decimal **JSON Diff**.

<p align="center">
  <img src="assets/demos/history-diff.gif" alt="History comparison showing Text Diff and exact decimal JSON Diff with deltas and percentages" width="900" />
</p>

## Collections

Organize requests into nested collections, reorder them with native Drag & Drop (with hover auto-expand, edge auto-scroll, and `Escape` cancel), and filter instantly from the sidebar or **Quick Search** (`Ctrl+P`).

<p align="center">
  <img src="assets/demos/collections.gif" alt="Organizing requests in nested collections with Drag and Drop and live search" width="900" />
</p>

## Appearance

Open **Settings** (`Ctrl+,`) → **Appearance** to switch between `System`, `Light`, and `Dark` modes, 13 built-in themes (7 Dark, 6 Light), 3 interface densities (`Compact`, `Comfortable`, `Spacious`), and editor font sizes from `11 px` to `22 px`.

<p align="center">
  <img src="assets/demos/appearance.gif" alt="Switching dark themes, light themes, interface density, and editor font size in Settings" width="900" />
</p>

## Security and Data Storage

- **Data directory:** `$XDG_DATA_HOME/curlforge/` (fallback `~/.local/share/curlforge/`), dir mode `0700`, files `0600`.
- **SQLite is not encrypted** — only `Secret` variable values stay in the system keyring. Plain text in templates, non-secret variables, clipboard copies of **Resolved**, and raw response bodies are not encrypted or scrubbed.
- **External adapters are trusted local programs** (not sandboxed). Review adapters before installing.
- **Isolation note:** Setting custom `XDG_*` variables isolates SQLite, history, and adapters, **not** your desktop Secret Service daemon (`KWallet` / `GNOME Keyring`). Use a separate `dbus-run-session` when running isolated tests or demos.
- **No telemetry, analytics, or cloud sync.**

Read the full details in [docs/security.md](docs/security.md).

## Documentation

- [Installation Guide](docs/installation.md)
- [User Guide](docs/user-guide.md)
- [Adapter Development Guide](docs/adapter-development.md)
- [Adapter Protocol v1](docs/adapter-protocol.md)
- [Security & Data Storage](docs/security.md)
- [Color Themes & Attribution](docs/themes.md)
- [Design System](docs/design-system.md)
- [Manual Release Process](docs/release-process.md)
- [Changelog](CHANGELOG.md)
- [Demo Recording Scenarios](examples/demo/README.md)

## Building from Source & Checks

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo build --locked
cargo build --release --locked
git diff --check
```

## Contributing

Contributions and bug reports are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md) and [SECURITY.md](SECURITY.md).

## License

CurlForge is licensed under the [MIT License](LICENSE). Third-party notices and full upstream license texts are provided in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) and [`licenses/`](licenses/).
