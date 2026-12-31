#!/usr/bin/env bash
set -euo pipefail

APP_ID="io.github.bloodyangel22.curlforge"
BIN_NAME="curlforge"

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd -- "${SCRIPT_DIR}/.." && pwd)"
DIST_DIR="${REPO_ROOT}/dist"

for tool in cargo rustc sha256sum; do
  if ! command -v "${tool}" >/dev/null 2>&1; then
    echo "Error: required tool '${tool}' was not found in PATH." >&2
    exit 1
  fi
done

OS_NAME="$(uname -s)"
ARCH="$(uname -m)"
if [[ "${OS_NAME}" != "Linux" ]]; then
  echo "Error: AppImage builds target Linux (detected: ${OS_NAME})." >&2
  exit 1
fi
if [[ "${ARCH}" != "x86_64" ]]; then
  echo "Error: this script currently builds x86_64 AppImages (detected: ${ARCH})." >&2
  exit 1
fi

VERSION="$(awk -F'"' '/^version[[:space:]]*=[[:space:]]*"/ { print $2; exit }' "${REPO_ROOT}/Cargo.toml")"
if [[ -z "${VERSION}" ]]; then
  echo "Error: failed to read package version from Cargo.toml." >&2
  exit 1
fi

# Locate appimagetool locally; never download automatically without explicit opt-in.
APPIMAGETOOL_BIN="${APPIMAGETOOL:-}"
if [[ -z "${APPIMAGETOOL_BIN}" ]] && command -v appimagetool >/dev/null 2>&1; then
  APPIMAGETOOL_BIN="$(command -v appimagetool)"
fi

if [[ -z "${APPIMAGETOOL_BIN}" || ! -x "${APPIMAGETOOL_BIN}" ]]; then
  echo "Error: 'appimagetool' was not found." >&2
  echo "" >&2
  echo "Download the official pinned release manually, verify its checksum, and run:" >&2
  echo "  APPIMAGETOOL=/path/to/appimagetool-x86_64.AppImage ./scripts/build-appimage.sh" >&2
  echo "Official releases: https://github.com/AppImage/appimagetool/releases" >&2
  exit 1
fi

echo "Building CurlForge v${VERSION} release binary..."
(cd -- "${REPO_ROOT}" && cargo build --release --locked)

BIN_PATH="${REPO_ROOT}/target/release/${BIN_NAME}"
if [[ ! -x "${BIN_PATH}" ]]; then
  echo "Error: release binary missing after build: ${BIN_PATH}" >&2
  exit 1
fi

WORK_DIR="$(mktemp -d)"
trap 'rm -rf -- "${WORK_DIR}"' EXIT
APPDIR="${WORK_DIR}/CurlForge.AppDir"
OUT_PATH="${DIST_DIR}/CurlForge-${VERSION}-${ARCH}.AppImage"

mkdir -p -- \
  "${DIST_DIR}" \
  "${APPDIR}/usr/bin" \
  "${APPDIR}/usr/share/applications" \
  "${APPDIR}/usr/share/metainfo" \
  "${APPDIR}/usr/share/doc/curlforge" \
  "${APPDIR}/usr/share/icons/hicolor/scalable/apps"

# Copy only the application binary, desktop metadata, icons, and licenses.
# Intentionally do NOT bundle system GPU/Vulkan/Wayland/glibc drivers, D-Bus,
# Secret Service daemons, or the system curl binary.
install -m 0755 -- "${BIN_PATH}" "${APPDIR}/usr/bin/${BIN_NAME}"

cat > "${APPDIR}/AppRun" <<'EOF'
#!/bin/sh
set -eu
HERE="$(dirname "$(readlink -f "$0")")"
exec "${HERE}/usr/bin/curlforge" "$@"
EOF
chmod 0755 -- "${APPDIR}/AppRun"

install -m 0644 -- \
  "${REPO_ROOT}/packaging/linux/${APP_ID}.desktop" \
  "${APPDIR}/${APP_ID}.desktop"
install -m 0644 -- \
  "${REPO_ROOT}/packaging/linux/${APP_ID}.desktop" \
  "${APPDIR}/usr/share/applications/${APP_ID}.desktop"
install -m 0644 -- \
  "${REPO_ROOT}/packaging/linux/${APP_ID}.metainfo.xml" \
  "${APPDIR}/usr/share/metainfo/${APP_ID}.metainfo.xml"
install -m 0644 -- \
  "${REPO_ROOT}/assets/branding/curlforge.svg" \
  "${APPDIR}/usr/share/icons/hicolor/scalable/apps/${APP_ID}.svg"

for size in 16 24 32 48 64 128 256 512; do
  src_png="${REPO_ROOT}/assets/branding/icons/${size}x${size}.png"
  if [[ ! -f "${src_png}" ]]; then
    echo "Error: missing icon PNG: ${src_png}" >&2
    exit 1
  fi
  mkdir -p -- "${APPDIR}/usr/share/icons/hicolor/${size}x${size}/apps"
  install -m 0644 -- "${src_png}" "${APPDIR}/usr/share/icons/hicolor/${size}x${size}/apps/${APP_ID}.png"
done

# Top-level icon required by appimagetool and desktop AppImage launchers.
install -m 0644 -- \
  "${REPO_ROOT}/assets/branding/icons/256x256.png" \
  "${APPDIR}/${APP_ID}.png"
ln -sf -- "${APP_ID}.png" "${APPDIR}/.DirIcon"

install -m 0644 -- "${REPO_ROOT}/LICENSE" "${APPDIR}/usr/share/doc/curlforge/LICENSE"
install -m 0644 -- "${REPO_ROOT}/THIRD_PARTY_NOTICES.md" "${APPDIR}/usr/share/doc/curlforge/THIRD_PARTY_NOTICES.md"
mkdir -p -- "${APPDIR}/usr/share/doc/curlforge/licenses"
cp -a -- "${REPO_ROOT}/licenses/." "${APPDIR}/usr/share/doc/curlforge/licenses/"

echo "Packaging AppImage with: ${APPIMAGETOOL_BIN}"
# Use extract-and-run when FUSE is unavailable in build environments.
if [[ "${APPIMAGETOOL_BIN}" == *.AppImage ]] && [[ ! -e /dev/fuse ]]; then
  ARCH="${ARCH}" "${APPIMAGETOOL_BIN}" --appimage-extract-and-run --no-appstream "${APPDIR}" "${OUT_PATH}"
else
  ARCH="${ARCH}" "${APPIMAGETOOL_BIN}" --no-appstream "${APPDIR}" "${OUT_PATH}"
fi

chmod 0755 -- "${OUT_PATH}"

(
  cd -- "${DIST_DIR}"
  shopt -s nullglob
  files=(curlforge-*.tar.gz CurlForge-*.AppImage)
  if [[ "${#files[@]}" -gt 0 ]]; then
    sha256sum -- "${files[@]}" > SHA256SUMS
    sha256sum -c SHA256SUMS
  fi
)

echo ""
echo "AppImage created:"
echo "  ${OUT_PATH}"
echo "  ${DIST_DIR}/SHA256SUMS"
