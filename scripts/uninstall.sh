#!/usr/bin/env bash
set -euo pipefail

APP_ID="io.github.bloodyangel22.curlforge"
BIN_NAME="curlforge"

BIN_DIR="${CURLFORGE_BIN_DIR:-${HOME}/.local/bin}"
DATA_HOME="${XDG_DATA_HOME:-${HOME}/.local/share}"

if [[ -z "${BIN_DIR}" || -z "${DATA_HOME}" ]]; then
  echo "Error: target directory path must not be empty." >&2
  exit 1
fi

case "${DATA_HOME}" in
  /*) ;;
  *)
    echo "Error: XDG_DATA_HOME must be an absolute path (got: ${DATA_HOME})." >&2
    exit 1
    ;;
esac

case "${BIN_DIR}" in
  /*) ;;
  *)
    echo "Error: CURLFORGE_BIN_DIR must be an absolute path (got: ${BIN_DIR})." >&2
    exit 1
    ;;
esac

APPS_DIR="${DATA_HOME}/applications"
METAINFO_DIR="${DATA_HOME}/metainfo"
ICONS_BASE="${DATA_HOME}/icons/hicolor"

TARGETS=(
  "${BIN_DIR}/${BIN_NAME}"
  "${APPS_DIR}/${APP_ID}.desktop"
  "${METAINFO_DIR}/${APP_ID}.metainfo.xml"
  "${ICONS_BASE}/scalable/apps/${APP_ID}.svg"
  "${ICONS_BASE}/16x16/apps/${APP_ID}.png"
  "${ICONS_BASE}/24x24/apps/${APP_ID}.png"
  "${ICONS_BASE}/32x32/apps/${APP_ID}.png"
  "${ICONS_BASE}/48x48/apps/${APP_ID}.png"
  "${ICONS_BASE}/64x64/apps/${APP_ID}.png"
  "${ICONS_BASE}/128x128/apps/${APP_ID}.png"
  "${ICONS_BASE}/256x256/apps/${APP_ID}.png"
  "${ICONS_BASE}/512x512/apps/${APP_ID}.png"
)

REMOVED=0
for path in "${TARGETS[@]}"; do
  if [[ -f "${path}" || -L "${path}" ]]; then
    rm -f -- "${path}"
    echo "Removed: ${path}"
    REMOVED=$((REMOVED + 1))
  fi
done

if [[ "${CURLFORGE_SKIP_CACHE_UPDATE:-0}" != "1" ]]; then
  if command -v update-desktop-database >/dev/null 2>&1 && [[ -d "${APPS_DIR}" ]]; then
    update-desktop-database -- "${APPS_DIR}" >/dev/null 2>&1 || true
  fi
  if command -v gtk-update-icon-cache >/dev/null 2>&1 && [[ -d "${ICONS_BASE}" ]]; then
    gtk-update-icon-cache -f -t -- "${ICONS_BASE}" >/dev/null 2>&1 || true
  fi
fi

if [[ "${REMOVED}" -eq 0 ]]; then
  echo "No CurlForge installation files were found in:"
  echo "  ${BIN_DIR}"
  echo "  ${DATA_HOME}"
else
  echo "Removed ${REMOVED} CurlForge installation file(s)."
fi

echo ""
echo "User data was preserved:"
echo "  Data directory: ${DATA_HOME}/curlforge (SQLite database, history, adapters)"
echo "  Keyring:        Secret Service entries (prefix: curlforge:secret:*)"
