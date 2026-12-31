# Third-Party Notices

CurlForge is licensed under the [MIT License](LICENSE).
The binary and source repository also include or adapt the following third-party components,
each governed by its own license terms.

## Direct Rust Dependencies (`Cargo.toml`)

| Crate | Version | License | Notes |
| --- | --- | --- | --- |
| `gpui-kit` (includes `gpui`, `gpui-base`, `gpui-component`) | 1.2.0 | Apache-2.0 | Native desktop UI framework and components |
| `gpui-kit-assets` | 1.2.0 | Apache-2.0 | Bundled UI icon asset loader |
| `rusqlite` | 0.44.0 | MIT | SQLite bindings (`bundled` feature compiles SQLite, which is in the Public Domain) |
| `oo7` | 0.7.3 | MIT | Freedesktop Secret Service D-Bus client |
| `futures-lite` | 2.7.0 | Apache-2.0 OR MIT | Lightweight async runtime helpers for `oo7` |
| `uuid` | 1.30.0 | Apache-2.0 OR MIT | UUID v4 identifiers |
| `serde` | 1.0.230 | MIT OR Apache-2.0 | Serialization framework |
| `serde_json` | 1.0.157 | MIT OR Apache-2.0 | Strict RFC 8259 JSON parser (`arbitrary_precision`) |
| `quick-xml` | 0.41.0 | MIT | Streaming XML parser |
| `similar` | 2.7.0 | Apache-2.0 | Text diff and unified diff generation |

## Notable Transitive Dependencies (`Cargo.lock`)

Most transitive crates in `Cargo.lock` are licensed under permissive terms (`MIT`, `Apache-2.0`,
`BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Zlib`, `Unicode-3.0`, `CC0-1.0`, `BSL-1.0`, `0BSD`,
`Unlicense`, or `NCSA`).

| Crate | Version | License | Notes |
| --- | --- | --- | --- |
| `option-ext` | 0.2.0 | MPL-2.0 | Unmodified file-level copyleft transitive crate ([license](licenses/LICENSE-MPL-2.0.txt), source: https://github.com/soc/option-ext) |
| `r-efi` | 5.3.0 / 7.2.0 | MIT OR Apache-2.0 OR LGPL-2.1-or-later | Used under MIT / Apache-2.0 |
| `self_cell` | 1.3.0 | Apache-2.0 OR GPL-2.0-only | Used under Apache-2.0 |
| `cbindgen` | 0.28.0 / 0.29.4 | MPL-2.0 | Build-time only dependency |
| `dwrote` | 0.11.5 | MPL-2.0 | Windows-only transitive crate (not linked on Linux) |

The complete dependency list and versions are pinned in `Cargo.lock`.

## Bundled License Texts (`licenses/`)

Both the source repository and the distributed Linux archive / AppImage include full upstream license texts:

- [`LICENSE-APACHE-2.0.txt`](licenses/LICENSE-APACHE-2.0.txt) — Apache License 2.0 (`similar`, `gpui-kit`, `gpui-kit-assets`, dual-licensed crates)
- [`LICENSE-GPUI-APACHE-2.0.txt`](licenses/LICENSE-GPUI-APACHE-2.0.txt) — GPUI (`gpui`) Apache License 2.0
- [`LICENSE-LUCIDE-ISC.txt`](licenses/LICENSE-LUCIDE-ISC.txt) — Lucide Icons (ISC License)
- [`LICENSE-MPL-2.0.txt`](licenses/LICENSE-MPL-2.0.txt) — Mozilla Public License 2.0 (`option-ext`, unmodified)
- [`LICENSE-RUSQLITE-MIT.txt`](licenses/LICENSE-RUSQLITE-MIT.txt) — `rusqlite` (MIT)
- [`LICENSE-OO7-MIT.txt`](licenses/LICENSE-OO7-MIT.txt) — `oo7` (MIT)
- [`LICENSE-QUICK-XML-MIT.txt`](licenses/LICENSE-QUICK-XML-MIT.txt) — `quick-xml` (MIT)
- [`LICENSE-SERDE-MIT.txt`](licenses/LICENSE-SERDE-MIT.txt) — `serde` / `serde_json` (MIT)
- [`LICENSE-UUID-MIT.txt`](licenses/LICENSE-UUID-MIT.txt) — `uuid` (MIT)
- [`LICENSE-FUTURES-LITE-MIT.txt`](licenses/LICENSE-FUTURES-LITE-MIT.txt) — `futures-lite` (MIT)
- [`LICENSE-APPIMAGE-RUNTIME-MIT.txt`](licenses/LICENSE-APPIMAGE-RUNTIME-MIT.txt) — AppImage `type2-runtime` (MIT, bundled inside the `.AppImage` executable only)

## Bundled Icons

- **CurlForge Request Engine icon** (`assets/branding/`): Original artwork created for CurlForge, licensed under the MIT License. It does not reuse the official curl project logo.
- **Lucide Icons** (embedded via `gpui-kit-assets`): Licensed under the **ISC License**, Copyright (c) 2026 Lucide Icons and Contributors.

## Built-in Color Themes

CurlForge ships 13 built-in color themes (`src/ui/themes.rs`). Full adaptation and contrast notes are documented in [docs/themes.md](docs/themes.md).

| Theme | Author / Project | License | Source |
| --- | --- | --- | --- |
| Graphite Dark | CurlForge | MIT | Built-in default |
| One Dark | Atom / GitHub Inc. | MIT | https://github.com/atom/one-dark-syntax |
| Catppuccin Mocha / Latte | Catppuccin | MIT | https://github.com/catppuccin/palette |
| Tokyo Night | enkia / tokyo-night | MIT | https://github.com/tokyo-night/tokyo-night-vscode-theme |
| Nord | Arctic Ice Studio / Sven Greb | MIT | https://github.com/nordtheme/nord |
| Gruvbox Dark / Light | Pavel Pertsev (morhetz) | MIT/X11 | https://github.com/morhetz/gruvbox |
| GitHub Dark / Light | GitHub (Primer) | MIT | https://github.com/primer/github-vscode-theme |
| Solarized Light | Ethan Schoonover | MIT | https://github.com/altercation/solarized |
| Rosé Pine Dawn | Rosé Pine | MIT | https://github.com/rose-pine/rose-pine-theme |
| Light Owl | Sarah Drasner | MIT | https://github.com/sdras/night-owl-vscode-theme |

## System Runtime Libraries (Not Bundled)

On Linux, the dynamic binary and AppImage rely on system-provided libraries including glibc,
Wayland client libraries, `libxkbcommon`, Vulkan loader and GPU drivers, `fontconfig`,
`freetype`, D-Bus / Secret Service daemon, and the system `curl` binary (`>= 8.3.0`).
