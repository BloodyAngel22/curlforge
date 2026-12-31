# Installation Guide

CurlForge `v0.1.0` supports Linux (`x86_64`) with a Wayland-first desktop UI.
Choose one of the three supported installation methods below.

## Runtime Requirements

- **Linux `x86_64`** (Wayland compositor recommended; X11/XWayland may also work depending on your desktop stack)
- **System `curl` >= `8.3.0`** in `PATH` (required for `--write-out %output{...}` response capture)
- **System libraries:** `libxkbcommon`, Vulkan loader and GPU driver, `fontconfig`, `freetype`, D-Bus
- **Secret Service daemon** (KDE `ksecretd`/KWallet6 or `gnome-keyring-daemon`) for persistent `Secret` variables
  - If no Secret Service daemon is available, CurlForge still starts and keeps secrets in memory for the current session only.

> **glibc compatibility notice:** The `v0.1.0` prebuilt binary archive and AppImage are compiled on **Ubuntu 24.04 LTS** and require **`glibc >= 2.39`**. This supports Ubuntu 24.04+, Debian 13+, Fedora 40+, Arch Linux, and other distributions with glibc 2.39 or newer. If your distribution ships an older glibc (for example Ubuntu 22.04 LTS or Debian 12), [build from source](#option-3-build-from-source) instead.

---

## Option 1: Prebuilt Linux Archive (`.tar.gz`)

No Rust toolchain or `sudo` is required.

1. Download `curlforge-0.1.0-linux-x86_64.tar.gz` and `SHA256SUMS` from the release page.
2. Verify the checksum:
   ```bash
   sha256sum -c SHA256SUMS --ignore-missing
   ```
3. Extract and run the user-level installer:
   ```bash
   tar -xzf curlforge-0.1.0-linux-x86_64.tar.gz
   cd curlforge-0.1.0-linux-x86_64
   ./install.sh
   ```

What `./install.sh` installs (without `sudo`):

| Item | Destination |
| --- | --- |
| Binary | `~/.local/bin/curlforge` |
| Desktop entry | `$XDG_DATA_HOME/applications/io.github.bloodyangel22.curlforge.desktop` |
| AppStream metadata | `$XDG_DATA_HOME/metainfo/io.github.bloodyangel22.curlforge.metainfo.xml` |
| Icons | `$XDG_DATA_HOME/icons/hicolor/` (`scalable` SVG + `16×16` to `512×512` PNG) |

When `XDG_DATA_HOME` is unset or relative, `~/.local/share` is used.

You can also run CurlForge directly from the extracted folder without installing:

```bash
./bin/curlforge
```

### Updating

Download the new archive and run `./install.sh` again. It replaces the binary, desktop entry, metainfo, and icons cleanly while keeping all user data intact.

### Uninstalling

Run from the extracted archive (or from the repository via `./scripts/uninstall.sh`):

```bash
./uninstall.sh
```

Uninstalling removes **only** CurlForge's installed program files. Your SQLite database, history, adapters, settings, and Secret Service keyring entries are preserved.

---

## Option 2: AppImage

No Rust toolchain or `sudo` is required.

1. Download `CurlForge-0.1.0-x86_64.AppImage` and `SHA256SUMS`.
2. Verify the checksum:
   ```bash
   sha256sum -c SHA256SUMS --ignore-missing
   ```
3. Make it executable and run it:
   ```bash
   chmod +x CurlForge-0.1.0-x86_64.AppImage
   ./CurlForge-0.1.0-x86_64.AppImage
   ```

Note: This AppImage intentionally does **not** bundle system GPU/Vulkan drivers, Wayland libraries, D-Bus, Secret Service daemons, or the system `curl` binary.

### Running Without FUSE

If your system lacks FUSE (`libfuse.so.2` / `fusermount`), extract and run the AppImage directly:

```bash
./CurlForge-0.1.0-x86_64.AppImage --appimage-extract
./squashfs-root/AppRun
```

---

## Option 3: Build from Source

Minimum Rust version: **`1.95`** (required by `oo7 0.7.3`; tested with **`1.100.1`**).

### System Packages

#### Fedora (verified on Fedora Linux 44)

```bash
sudo dnf install gcc cmake pkgconf wayland-devel libxkbcommon-devel \
  vulkan-loader-devel fontconfig-devel freetype-devel curl
```

#### Ubuntu / Debian (documented from official package names — not directly tested in this release)

```bash
sudo apt install build-essential cmake pkg-config libwayland-dev libxkbcommon-dev \
  libvulkan-dev libfontconfig1-dev libfreetype-dev curl
```

> Note: Check `curl --version`. Distributions with `curl < 8.3.0` need a newer `curl` binary in `PATH` to execute HTTP requests.

#### Arch Linux (documented from official package names — not directly tested in this release)

```bash
sudo pacman -S --needed base-devel cmake pkgconf wayland libxkbcommon \
  vulkan-icd-loader fontconfig freetype2 curl
```

### Clone, Build, and Run

```bash
git clone https://github.com/BloodyAngel22/curlforge.git
cd curlforge
cargo build --release --locked
./target/release/curlforge
```

Optional user-level desktop integration after building:

```bash
./scripts/install.sh
```

---

### Optional Portable Release Build (`Ubuntu 24.04 LTS` / `glibc 2.39`)

CurlForge does not use CI/CD. For manual portable release builds, an optional Podman/Docker recipe is provided at [`packaging/linux/Dockerfile.ubuntu24`](../packaging/linux/Dockerfile.ubuntu24):

```bash
podman build -t curlforge-builder:ubuntu24 -f packaging/linux/Dockerfile.ubuntu24 .
podman run --rm -v "$PWD:/work:Z" -w /work curlforge-builder:ubuntu24 ./scripts/build-release.sh
```

### Testing & Isolation Note

Setting custom `XDG_DATA_HOME` / `XDG_CONFIG_HOME` / `XDG_CACHE_HOME` isolates SQLite, history, adapters, and settings, but does **not** isolate your desktop Secret Service daemon (`KWallet` / `GNOME Keyring`). Wrap isolated test or demo launches in `dbus-run-session` so they cannot access your personal keyring entries.

## User Data Locations

All CurlForge binaries (archive, AppImage, and source build) share the same XDG data directory:

- **SQLite database:** `$XDG_DATA_HOME/curlforge/curlforge.sqlite3` (fallback `~/.local/share/curlforge/curlforge.sqlite3`)
- **History body files:** `$XDG_DATA_HOME/curlforge/history/<run_id>.body`
- **Installed adapters:** `$XDG_DATA_HOME/curlforge/adapters/<id>/`
- **Secrets:** Linux Secret Service over D-Bus (`org.freedesktop.secrets`, key prefix `curlforge:secret:`)

## Troubleshooting

- **`curlforge: command not found` after `./install.sh`:** Make sure `~/.local/bin` is in your `PATH`:
  ```bash
  export PATH="$HOME/.local/bin:$PATH"
  ```
- **HTTP execution fails with a curl version error:** Verify `curl --version` reports `8.3.0` or newer.
- **Yellow banner "Keyring unavailable":** Start your desktop Secret Service daemon (`ksecretd`/KWallet6 or `gnome-keyring-daemon`). Until then, `Secret` variables stay in memory for the current session only.
- **App shows a generic icon or fails to group on Wayland:** Run `./install.sh` so `io.github.bloodyangel22.curlforge.desktop` and the `hicolor` icons match the window's Wayland `app_id`.
- **Error `GLIBC_2.39 not found`:** Your distribution has an older glibc than the prebuilt binary. Build from source using the steps above.
