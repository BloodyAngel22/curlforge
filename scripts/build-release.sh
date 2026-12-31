#!/usr/bin/env bash
set -euo pipefail

APP_ID="io.github.bloodyangel22.curlforge"
BIN_NAME="curlforge"

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd -- "${SCRIPT_DIR}/.." && pwd)"
DIST_DIR="${REPO_ROOT}/dist"

for tool in cargo rustc tar sha256sum; do
  if ! command -v "${tool}" >/dev/null 2>&1; then
    echo "Error: required tool '${tool}' was not found in PATH." >&2
    exit 1
  fi
done

OS_NAME="$(uname -s)"
ARCH="$(uname -m)"
if [[ "${OS_NAME}" != "Linux" ]]; then
  echo "Error: this release script targets Linux (detected: ${OS_NAME})." >&2
  exit 1
fi
if [[ "${ARCH}" != "x86_64" ]]; then
  echo "Error: this release script currently packages x86_64 binaries (detected: ${ARCH})." >&2
  exit 1
fi

VERSION="$(awk -F'"' '/^version[[:space:]]*=[[:space:]]*"/ { print $2; exit }' "${REPO_ROOT}/Cargo.toml")"
if [[ -z "${VERSION}" ]]; then
  echo "Error: failed to read package version from Cargo.toml." >&2
  exit 1
fi

echo "Building CurlForge v${VERSION} (${OS_NAME} ${ARCH})..."
(cd -- "${REPO_ROOT}" && cargo build --release --locked)

BIN_PATH="${REPO_ROOT}/target/release/${BIN_NAME}"
if [[ ! -x "${BIN_PATH}" ]]; then
  echo "Error: release binary missing after build: ${BIN_PATH}" >&2
  exit 1
fi

PKG_NAME="curlforge-${VERSION}-linux-${ARCH}"
ARCHIVE_PATH="${DIST_DIR}/${PKG_NAME}.tar.gz"
STAGE_BASE="$(mktemp -d)"
trap 'rm -rf -- "${STAGE_BASE}"' EXIT
STAGE_DIR="${STAGE_BASE}/${PKG_NAME}"

mkdir -p -- \
  "${DIST_DIR}" \
  "${STAGE_DIR}/bin" \
  "${STAGE_DIR}/share/applications" \
  "${STAGE_DIR}/share/metainfo" \
  "${STAGE_DIR}/share/icons/hicolor/scalable/apps"

install -m 0755 -- "${BIN_PATH}" "${STAGE_DIR}/bin/${BIN_NAME}"
install -m 0755 -- "${REPO_ROOT}/scripts/install.sh" "${STAGE_DIR}/install.sh"
install -m 0755 -- "${REPO_ROOT}/scripts/uninstall.sh" "${STAGE_DIR}/uninstall.sh"
install -m 0644 -- \
  "${REPO_ROOT}/packaging/linux/${APP_ID}.desktop" \
  "${STAGE_DIR}/share/applications/${APP_ID}.desktop"
install -m 0644 -- \
  "${REPO_ROOT}/packaging/linux/${APP_ID}.metainfo.xml" \
  "${STAGE_DIR}/share/metainfo/${APP_ID}.metainfo.xml"
install -m 0644 -- \
  "${REPO_ROOT}/assets/branding/curlforge.svg" \
  "${STAGE_DIR}/share/icons/hicolor/scalable/apps/${APP_ID}.svg"

for size in 16 24 32 48 64 128 256 512; do
  src_png="${REPO_ROOT}/assets/branding/icons/${size}x${size}.png"
  if [[ ! -f "${src_png}" ]]; then
    echo "Error: missing icon PNG: ${src_png}" >&2
    exit 1
  fi
  mkdir -p -- "${STAGE_DIR}/share/icons/hicolor/${size}x${size}/apps"
  install -m 0644 -- "${src_png}" "${STAGE_DIR}/share/icons/hicolor/${size}x${size}/apps/${APP_ID}.png"
done

install -m 0644 -- "${REPO_ROOT}/LICENSE" "${STAGE_DIR}/LICENSE"
install -m 0644 -- "${REPO_ROOT}/THIRD_PARTY_NOTICES.md" "${STAGE_DIR}/THIRD_PARTY_NOTICES.md"
mkdir -p -- "${STAGE_DIR}/licenses"
cp -a -- "${REPO_ROOT}/licenses/." "${STAGE_DIR}/licenses/"

cat > "${STAGE_DIR}/README.txt" <<EOF
CurlForge v${VERSION} (Linux ${ARCH})
======================================

Run directly without installing:
  ./bin/curlforge

Install for the current user (no sudo required):
  ./install.sh

This installs:
  - Binary:   ~/.local/bin/curlforge
  - Desktop:  \$XDG_DATA_HOME/applications/${APP_ID}.desktop
  - Metainfo: \$XDG_DATA_HOME/metainfo/${APP_ID}.metainfo.xml
  - Icons:    \$XDG_DATA_HOME/icons/hicolor/

Uninstall (preserves user data and keyring secrets):
  ./uninstall.sh

Runtime requirements:
  - System curl >= 8.3.0 in PATH
  - Wayland compositor (or compatible X11/XWayland environment)
  - Vulkan loader / GPU driver, libxkbcommon, fontconfig, freetype
  - Secret Service daemon (ksecretd / KWallet6 or gnome-keyring-daemon) for persistent Secret variables

Documentation: https://github.com/BloodyAngel22/curlforge
License: MIT (see LICENSE and THIRD_PARTY_NOTICES.md)
EOF

tar -C "${STAGE_BASE}" -czf "${ARCHIVE_PATH}" "${PKG_NAME}"

# Regenerate SHA256SUMS for all packaged artifacts currently in dist/.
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
echo "Release archive created:"
echo "  ${ARCHIVE_PATH}"
echo "  ${DIST_DIR}/SHA256SUMS"
