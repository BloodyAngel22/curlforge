# Contributing to CurlForge

Thank you for your interest in contributing to CurlForge.

## Development Environment

- **OS:** Linux (`x86_64`, Wayland-first)
- **Rust:** `>= 1.95` (tested with `1.100.1`)
- **System `curl`:** `>= 8.3.0`
- System build packages are listed in [docs/installation.md](docs/installation.md).

## Project Structure

- `src/model/` — Domain logic, static cURL parser, `PreparedRequest`, `curl` executor, SQLite storage, `StorageWorker`, Secret Service integration, history, diffs, and external adapter protocol/runner/manager. Must stay independent from GPUI types.
- `src/ui/` — GPUI views, design tokens (`theme.rs`), built-in themes (`themes.rs`), reusable components (`components.rs`), command registry (`commands.rs`), and interaction handlers.
- `assets/branding/` — Official Request Engine SVG icons and rasterized PNGs.
- `packaging/linux/` — Desktop entry and AppStream metainfo.
- `scripts/` — Manual install, uninstall, and release packaging scripts.
- `examples/` — Public Python/Go adapter examples and isolated demo server.
- `docs/` — User, security, theme, design-system, adapter, and release documentation.

## Checks Before Opening a Pull Request

CurlForge does not use CI/CD. Please run all local checks before submitting a PR:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo build --locked
cargo build --release --locked
git diff --check
```

If you touch desktop or packaging files, also run:

```bash
desktop-file-validate packaging/linux/io.github.bloodyangel22.curlforge.desktop
appstreamcli validate --pedantic --no-net packaging/linux/io.github.bloodyangel22.curlforge.metainfo.xml
```

## Guidelines

- **UI changes:** Follow [docs/design-system.md](docs/design-system.md). Do not add hardcoded `rgb(...)` literals outside `src/ui/theme.rs` and `src/ui/themes.rs`, and keep focus trapping and layered `Escape` behavior intact.
- **Adding a theme:** Follow the checklist in [docs/themes.md](docs/themes.md), include upstream license attribution, and ensure `themes::tests` passes WCAG 2.2 AA contrast checks.
- **Adapter protocol:** Keep changes backwards-compatible with Protocol v1, update [docs/adapter-protocol.md](docs/adapter-protocol.md), and keep CurlForge domain-agnostic.
- **Test data:** Use only synthetic data (`example.com`, dummy tokens). Never commit real credentials, emails, private URLs, SQLite databases, history bodies, or personal files.
- **Icons:** Register any newly used Lucide icon in `ExtraIcons` in `src/main.rs` and cover it in `asset_tests`.
