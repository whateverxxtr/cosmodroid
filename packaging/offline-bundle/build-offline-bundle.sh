#!/usr/bin/env bash
# Builds portable CosmoDroid release archives (.zip for pure-Rust GitHub self-updater
# and .tar.zst for compact Linux distribution) plus optional All-in-One offline EROFS
# bundle and SHA256SUMS manifest.
#
# Usage:
#   ./packaging/offline-bundle/build-offline-bundle.sh \
#     [--bin-dir target/release] [--out-dir dist] [--erofs-dir /path/to/erofs-bundle]
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
BIN_DIR="${ROOT_DIR}/target/release"
OUT_DIR="${ROOT_DIR}/dist"
EROFS_DIR=""
ARCH="$(uname -m)"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --bin-dir)   BIN_DIR="$2"; shift 2 ;;
    --out-dir)   OUT_DIR="$2"; shift 2 ;;
    --erofs-dir) EROFS_DIR="$2"; shift 2 ;;
    --arch)      ARCH="$2"; shift 2 ;;
    *) echo "unknown flag: $1" >&2; exit 2 ;;
  esac
done

mkdir -p "${OUT_DIR}"
BIN_DIR="$(cd "${BIN_DIR}" && pwd)"
OUT_DIR="$(cd "${OUT_DIR}" && pwd)"
if [[ -n "${EROFS_DIR}" ]]; then
  EROFS_DIR="$(cd "${EROFS_DIR}" && pwd)"
fi

STAGE="$(mktemp -d)"
trap 'rm -rf "${STAGE}"' EXIT

mkdir -p \
  "${STAGE}/bin" \
  "${STAGE}/share/applications" \
  "${STAGE}/share/metainfo" \
  "${STAGE}/share/icons/hicolor/scalable/apps" \
  "${STAGE}/share/systemd/user" \
  "${STAGE}/share/udev/rules.d" \
  "${STAGE}/share/completions" \
  "${OUT_DIR}"

for bin in cosmodroid cosmodroid-daemon cosmodroid-ui cosmodroid-guest-agent; do
  if [[ ! -f "${BIN_DIR}/${bin}" ]]; then
    echo "error: missing binary ${BIN_DIR}/${bin}" >&2
    exit 1
  fi
  install -m755 "${BIN_DIR}/${bin}" "${STAGE}/bin/${bin}"
done

install -m644 "${ROOT_DIR}/LICENSE" "${STAGE}/LICENSE"
install -m644 "${ROOT_DIR}/README.md" "${STAGE}/README.md"
install -m644 "${ROOT_DIR}/packaging/desktop/io.github.cosmodroid.CosmoDroid.desktop" \
  "${STAGE}/share/applications/io.github.cosmodroid.CosmoDroid.desktop"
install -m644 "${ROOT_DIR}/packaging/desktop/io.github.cosmodroid.CosmoDroid.metainfo.xml" \
  "${STAGE}/share/metainfo/io.github.cosmodroid.CosmoDroid.metainfo.xml"
install -m644 "${ROOT_DIR}/crates/cosmodroid-ui/resources/icons/cosmodroid.svg" \
  "${STAGE}/share/icons/hicolor/scalable/apps/io.github.cosmodroid.CosmoDroid.svg"
install -m644 "${ROOT_DIR}/packaging/systemd/cosmodroid-daemon.service" \
  "${STAGE}/share/systemd/user/cosmodroid-daemon.service"
install -m644 "${ROOT_DIR}/packaging/udev/70-cosmodroid.rules" \
  "${STAGE}/share/udev/rules.d/70-cosmodroid.rules"

"${BIN_DIR}/cosmodroid" completions bash > "${STAGE}/share/completions/cosmodroid.bash"
"${BIN_DIR}/cosmodroid" completions zsh  > "${STAGE}/share/completions/_cosmodroid"
"${BIN_DIR}/cosmodroid" completions fish > "${STAGE}/share/completions/cosmodroid.fish"

ZIP_NAME="cosmodroid-linux-${ARCH}.zip"
TAR_NAME="cosmodroid-linux-${ARCH}.tar.zst"

# Pure-Rust self-updater reads .zip directly with zero external tools
(
  cd "${STAGE}"
  if command -v zip >/dev/null 2>&1; then
    zip -qr "${OUT_DIR}/${ZIP_NAME}" .
  else
    python3 -c '
import os, sys, zipfile
root, out_zip = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(out_zip, "w", compression=zipfile.ZIP_DEFLATED) as zf:
    for dirpath, _, filenames in os.walk(root):
        for fn in sorted(filenames):
            full = os.path.join(dirpath, fn)
            rel = os.path.relpath(full, root)
            zf.write(full, rel)
' "${STAGE}" "${OUT_DIR}/${ZIP_NAME}"
  fi
)

if command -v zstd >/dev/null 2>&1; then
  tar --zstd -cf "${OUT_DIR}/${TAR_NAME}" -C "${STAGE}" .
else
  TAR_NAME="cosmodroid-linux-${ARCH}.tar.gz"
  echo "note: 'zstd' CLI not found; falling back to ${TAR_NAME}" >&2
  tar -czf "${OUT_DIR}/${TAR_NAME}" -C "${STAGE}" .
fi

if [[ -n "${EROFS_DIR}" ]]; then
  if [[ ! -d "${EROFS_DIR}" ]]; then
    echo "error: --erofs-dir does not exist: ${EROFS_DIR}" >&2
    exit 1
  fi
  mkdir -p "${STAGE}/offline-image"
  cp -a "${EROFS_DIR}/." "${STAGE}/offline-image/"
  if command -v zstd >/dev/null 2>&1; then
    AIO_NAME="cosmodroid-all-in-one-linux-${ARCH}.tar.zst"
    tar --zstd -cf "${OUT_DIR}/${AIO_NAME}" -C "${STAGE}" .
  else
    AIO_NAME="cosmodroid-all-in-one-linux-${ARCH}.tar.gz"
    tar -czf "${OUT_DIR}/${AIO_NAME}" -C "${STAGE}" .
  fi
  echo "Built All-in-One offline bundle: ${OUT_DIR}/${AIO_NAME}"
fi

(
  cd "${OUT_DIR}"
  shopt -s nullglob
  FILES=(cosmodroid-*.zip cosmodroid-*.tar.zst cosmodroid-*.tar.gz cosmodroid_*.deb)
  sha256sum "${FILES[@]}" > SHA256SUMS
)

echo "Built release archives in ${OUT_DIR}:"
ls -lh "${OUT_DIR}"
