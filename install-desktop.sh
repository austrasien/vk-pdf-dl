#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")" && pwd)"
STABLE_BIN="${ROOT}/target/release/vk-pdf-dl"
APP_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}/applications"
DESKTOP="${APP_DIR}/org.omarchy.VkPdfDl.desktop"

# Prefer CARGO_TARGET_DIR (e.g. agent builds under /tmp/…) then fall back to ./target.
CANDIDATES=()
if [[ -n "${CARGO_TARGET_DIR:-}" ]]; then
  CANDIDATES+=("${CARGO_TARGET_DIR}/release/vk-pdf-dl")
fi
CANDIDATES+=("${ROOT}/target/release/vk-pdf-dl")

SRC=""
for c in "${CANDIDATES[@]}"; do
  if [[ -x "$c" ]]; then
    SRC="$c"
    break
  fi
done

if [[ -z "$SRC" ]]; then
  echo "Building release binary…"
  (cd "$ROOT" && cargo build --release)
  SRC="${CARGO_TARGET_DIR:-${ROOT}/target}/release/vk-pdf-dl"
fi

if [[ ! -x "$SRC" ]]; then
  echo "error: no release binary at ${SRC}" >&2
  exit 1
fi

# Desktop entry always launches a stable path under the repo (not /tmp).
mkdir -p "${ROOT}/target/release" "${ROOT}/download"
if [[ "$(readlink -f "$SRC")" != "$(readlink -f "$STABLE_BIN" 2>/dev/null || true)" ]]; then
  cp -f "$SRC" "$STABLE_BIN"
  chmod +x "$STABLE_BIN"
  echo "Synced binary → ${STABLE_BIN}"
fi

mkdir -p "$APP_DIR"

# Exec the binary directly (no `bash -lc`): a login shell can drop
# DBUS_SESSION_BUS_ADDRESS and break Brave cookie decryption via secret-tool.
cat >"$DESKTOP" <<EOF
[Desktop Entry]
Type=Application
Name=VK PDF Downloader
Comment=Download PDF comics from VK discussion boards
Exec=${STABLE_BIN}
Path=${ROOT}
Icon=folder-download
Terminal=false
Categories=Network;FileTransfer;
StartupNotify=true
EOF

chmod 644 "$DESKTOP"
update-desktop-database "$APP_DIR" 2>/dev/null || true
echo "Installed ${DESKTOP}"
echo "Binary: ${STABLE_BIN} ($(date -r "$STABLE_BIN" '+%Y-%m-%d %H:%M:%S' 2>/dev/null || true))"
