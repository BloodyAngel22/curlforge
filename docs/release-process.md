# Manual Release Process

CurlForge uses a **manual** release process. There is no CI/CD, no GitHub Actions workflow,
and no automated release publishing. The repository owner creates commits, tags, and GitHub
Releases manually after verifying the artifacts locally.

## Release Checklist (`vX.Y.Z`)

### 1. Update version and metadata

- Update `version = "X.Y.Z"` in `Cargo.toml` (single source of truth used by release scripts).
- Update `Cargo.lock` if needed: `cargo check --locked` (or `cargo generate-lockfile`).
- Update `<release version="X.Y.Z" type="stable" date="YYYY-MM-DD">` in `packaging/linux/io.github.bloodyangel22.curlforge.metainfo.xml` with the actual release date.
- Move entries in `CHANGELOG.md` from `Unreleased` to `[X.Y.Z] - YYYY-MM-DD`.

### 2. Run project checks

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo build --locked
cargo build --release --locked
git diff --check
desktop-file-validate packaging/linux/io.github.bloodyangel22.curlforge.desktop
appstreamcli validate --pedantic --no-net packaging/linux/io.github.bloodyangel22.curlforge.metainfo.xml
```

### 3. Build the portable release archive (`.tar.gz`, `glibc >= 2.39`)

Build inside the optional Ubuntu 24.04 LTS container so the binary works on Ubuntu 24.04+, Debian 13+, Fedora 40+, Arch Linux, and other modern Linux distributions:

```bash
podman build -t curlforge-builder:ubuntu24 -f packaging/linux/Dockerfile.ubuntu24 .
podman run --rm -v "$PWD:/work:Z" -w /work curlforge-builder:ubuntu24 ./scripts/build-release.sh
```

(Or run `./scripts/build-release.sh` directly on the host — note it will require the host's `glibc` version.)

This creates:
- `dist/curlforge-X.Y.Z-linux-x86_64.tar.gz` (includes `LICENSE`, `THIRD_PARTY_NOTICES.md`, and `licenses/`)
- `dist/SHA256SUMS`

### 4. Build the AppImage

Download a pinned official `appimagetool` release manually from
https://github.com/AppImage/appimagetool/releases and verify its SHA-256 checksum first.
Example with `1.9.1`:

```bash
curl -fSL -o /tmp/appimagetool-1.9.1-x86_64.AppImage \
  https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage
echo "ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0  /tmp/appimagetool-1.9.1-x86_64.AppImage" | sha256sum -c -
chmod +x /tmp/appimagetool-1.9.1-x86_64.AppImage

APPIMAGETOOL=/tmp/appimagetool-1.9.1-x86_64.AppImage ./scripts/build-appimage.sh
```

> Note: `appimagetool` fetches the AppImage `type2-runtime` binary from `AppImage/type2-runtime` unless a local runtime file is provided. For maximum compatibility with older Linux distributions (lower `glibc` requirement), run the build scripts inside an older stable Linux environment (such as an Ubuntu 22.04/24.04 or AlmaLinux 9 build environment) instead of a bleeding-edge distro.

### 5. Verify checksums and artifacts

```bash
(cd dist && sha256sum -c SHA256SUMS)
readelf -V target/release/curlforge | grep -oE 'GLIBC_[0-9.]+' | sort -Vu | tail -n 5
```

Test the archive in an isolated temporary directory without modifying your real data:

```bash
TMP="$(mktemp -d)"
tar -C "$TMP" -xzf dist/curlforge-X.Y.Z-linux-x86_64.tar.gz
CURLFORGE_BIN_DIR="$TMP/bin" XDG_DATA_HOME="$TMP/share" CURLFORGE_SKIP_CACHE_UPDATE=1 \
  "$TMP/curlforge-X.Y.Z-linux-x86_64/install.sh"
CURLFORGE_BIN_DIR="$TMP/bin" XDG_DATA_HOME="$TMP/share" CURLFORGE_SKIP_CACHE_UPDATE=1 \
  "$TMP/curlforge-X.Y.Z-linux-x86_64/uninstall.sh"
rm -rf "$TMP"
```

### 6. Commit, tag, and publish (owner only)

Review `git status` and `git diff` carefully. Ensure `dist/`, build artifacts, and any private files are not staged.

```bash
git add -A
git commit -m "chore: prepare release vX.Y.Z"
git tag -a vX.Y.Z -m "CurlForge vX.Y.Z"
git push origin main --tags
```

Create a new GitHub Release for tag `vX.Y.Z` at https://github.com/BloodyAngel22/curlforge/releases/new:
- Copy release notes from `CHANGELOG.md`.
- Attach all three files from `dist/`:
  - `curlforge-X.Y.Z-linux-x86_64.tar.gz`
  - `CurlForge-X.Y.Z-x86_64.AppImage`
  - `SHA256SUMS`
- State the minimum `glibc` version reported by `readelf -V`.
