#!/usr/bin/env bash
set -euo pipefail

APP_ID="io.github.bloodyangel22.curlforge"
BIN_NAME="curlforge"

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"

# Support running both from the repository (`scripts/install.sh`) and from an
# extracted release archive (`./install.sh`).
if [[ -f "${SCRIPT_DIR}/../Cargo.toml" && -d "${SCRIPT_DIR}/../packaging/linux" ]]; then
  SOURCE_ROOT="$(cd -- "${SCRIPT_DIR}/.." && pwd)"
  DEFAULT_BIN="${SOURCE_ROOT}/target/release/${BIN_NAME}"
  DESKTOP_SRC="${SOURCE_ROOT}/packaging/linux/${APP_ID}.desktop"
  METAINFO_SRC="${SOURCE_ROOT}/packaging/linux/${APP_ID}.metainfo.xml"
  ICON_SVG_SRC="${SOURCE_ROOT}/assets/branding/curlforge.svg"
  ICONS_DIR_SRC="${SOURCE_ROOT}/assets/branding/icons"
else
  SOURCE_ROOT="${SCRIPT_DIR}"
  DEFAULT_BIN="${SOURCE_ROOT}/bin/${BIN_NAME}"
  DESKTOP_SRC="${SOURCE_ROOT}/share/applications/${APP_ID}.desktop"
  METAINFO_SRC="${SOURCE_ROOT}/share/metainfo/${APP_ID}.metainfo.xml"
  ICON_SVG_SRC="${SOURCE_ROOT}/share/icons/hicolor/scalable/apps/${APP_ID}.svg"
  ICONS_DIR_SRC="${SOURCE_ROOT}/share/icons/hicolor"
fi

# Allow overriding installation roots for isolated testing.
# Never runs with sudo or modifies system-wide directories by default.
BIN_DIR="${CURLFORGE_BIN_DIR:-${HOME}/.local/bin}"
DATA_HOME="${XDG_DATA_HOME:-${HOME}/.local/share}"
BIN_SRC="${CURLFORGE_BINARY:-${1:-${DEFAULT_BIN}}}"

if [[ -z "${BIN_DIR}" || -z "${DATA_HOME}" ]]; then
  echo "Error: installation target path must not be empty." >&2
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

if [[ ! -f "${BIN_SRC}" ]]; then
  echo "Error: binary not found at: ${BIN_SRC}" >&2
  echo "Build it first with: cargo build --release --locked" >&2
  exit 1
fi

if [[ ! -x "${BIN_SRC}" ]]; then
  echo "Error: binary is not executable: ${BIN_SRC}" >&2
  exit 1
fi

for required_file in "${DESKTOP_SRC}" "${METAINFO_SRC}" "${ICON_SVG_SRC}"; do
  if [[ ! -f "${required_file}" ]]; then
    echo "Error: required desktop resource missing: ${required_file}" >&2
    exit 1
  fi
done

APPS_DIR="${DATA_HOME}/applications"
METAINFO_DIR="${DATA_HOME}/metainfo"
ICONS_BASE="${DATA_HOME}/icons/hicolor"
DEST_BIN="${BIN_DIR}/${BIN_NAME}"
DEST_DESKTOP="${APPS_DIR}/${APP_ID}.desktop"
DEST_METAINFO="${METAINFO_DIR}/${APP_ID}.metainfo.xml"
DEST_SVG="${ICONS_BASE}/scalable/apps/${APP_ID}.svg"

mkdir -p -- "${BIN_DIR}" "${APPS_DIR}" "${METAINFO_DIR}" "${ICONS_BASE}/scalable/apps"

# Install binary atomically via install(1), replacing any previous version cleanly.
install -m 0755 -- "${BIN_SRC}" "${DEST_BIN}"

# Escape Exec= path per freedesktop.org Desktop Entry Specification.
escape_desktop_exec() {
  local raw="$1"
  local escaped=""
  local i ch
  for ((i = 0; i < ${#raw}; i++)); do
    ch="${raw:i:1}"
    case "${ch}" in
      '\\' | '"' | '`' | '$') escaped+="\\${ch}" ;;
      '%') escaped+="%%" ;;
      *) escaped+="${ch}" ;;
    esac
  done
  printf '"%s"' "${escaped}"
}

EXEC_QUOTED="$(escape_desktop_exec "${DEST_BIN}")"
TMP_DESKTOP="$(mktemp --tmpdir="${APPS_DIR}" "${APP_ID}.desktop.XXXXXX")"
trap 'rm -f -- "${TMP_DESKTOP}"' EXIT

while IFS= read -r line || [[ -n "${line}" ]]; do
  if [[ "${line}" == Exec=* ]]; then
    printf 'Exec=%s\n' "${EXEC_QUOTED}" >> "${TMP_DESKTOP}"
  elif [[ "${line}" == TryExec=* ]]; then
    printf 'TryExec=%s\n' "${DEST_BIN}" >> "${TMP_DESKTOP}"
  else
    printf '%s\n' "${line}" >> "${TMP_DESKTOP}"
  fi
done < "${DESKTOP_SRC}"

chmod 0644 -- "${TMP_DESKTOP}"
mv -f -- "${TMP_DESKTOP}" "${DEST_DESKTOP}"
trap - EXIT

install -m 0644 -- "${METAINFO_SRC}" "${DEST_METAINFO}"
install -m 0644 -- "${ICON_SVG_SRC}" "${DEST_SVG}"

ICON_SIZES=(16 24 32 48 64 128 256 512)
INSTALLED_PNG_COUNT=0
for size in "${ICON_SIZES[@]}"; do
  src_png=""
  if [[ -f "${ICONS_DIR_SRC}/${size}x${size}.png" ]]; then
    src_png="${ICONS_DIR_SRC}/${size}x${size}.png"
  elif [[ -f "${ICONS_DIR_SRC}/${size}x${size}/apps/${APP_ID}.png" ]]; then
    src_png="${ICONS_DIR_SRC}/${size}x${size}/apps/${APP_ID}.png"
  fi
  if [[ -n "${src_png}" ]]; then
    dest_dir="${ICONS_BASE}/${size}x${size}/apps"
    mkdir -p -- "${dest_dir}"
    install -m 0644 -- "${src_png}" "${dest_dir}/${APP_ID}.png"
    INSTALLED_PNG_COUNT=$((INSTALLED_PNG_COUNT + 1))
  fi
done

if [[ "${INSTALLED_PNG_COUNT}" -eq 0 ]]; then
  echo "Error: no PNG icons found under: ${ICONS_DIR_SRC}" >&2
  exit 1
fi

if [[ "${CURLFORGE_SKIP_CACHE_UPDATE:-0}" != "1" ]]; then
  if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -- "${APPS_DIR}" >/dev/null 2>&1 || true
  fi
  if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t -- "${ICONS_BASE}" >/dev/null 2>&1 || true
  fi
fi

echo "CurlForge installed successfully:"
echo "  Binary:   ${DEST_BIN}"
echo "  Desktop:  ${DEST_DESKTOP}"
echo "  Metainfo: ${DEST_METAINFO}"
echo "  Icons:    ${ICONS_BASE} (scalable SVG + ${INSTALLED_PNG_COUNT} PNG sizes)"
echo ""
case ":${PATH}:" in
  *":${BIN_DIR}:"*) ;;
  *)
    echo "Note: ${BIN_DIR} is not currently in your PATH."
    echo "Add this line to your shell profile (~/.bashrc or ~/.zshrc):"
    echo "  export PATH=\"${BIN_DIR}:\$PATH\""
    echo ""
    ;;
esac
if command -v curl >/dev/null 2>&1; then
  echo "Detected system curl: $(curl --version | head -n 1)"
else
  echo "Warning: 'curl' was not found in PATH. Install curl >= 8.3.0 to execute HTTP requests." >&2
fi
