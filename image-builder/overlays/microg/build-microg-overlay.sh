#!/usr/bin/env bash
# Packages an open-source microG overlay directory into a read-only EROFS module (.erofs.zst).
# License: GPL-3.0-or-later — Zero proprietary binaries are committed to CosmoDroid.
#
# Usage:
#   ./build-microg-overlay.sh <staging_root_dir> <output_dir> [version]
#
# Expected staging layout inside <staging_root_dir>:
#   priv-app/GmsCore/GmsCore.apk
#   priv-app/FakeStore/FakeStore.apk
#   etc/permissions/privapp-permissions-microg.xml

set -euo pipefail

if [ "$#" -lt 2 ]; then
    echo "usage: $0 <staging_root_dir> <output_dir> [version]" >&2
    exit 1
fi

STAGING_DIR="$1"
OUT_DIR="$2"
VERSION="${3:-0.3.6}"

command -v mkfs.erofs >/dev/null 2>&1 || {
    echo "error: mkfs.erofs (erofs-utils) is required to build EROFS overlays" >&2
    exit 1
}
command -v zstd >/dev/null 2>&1 || {
    echo "error: zstd is required to compress EROFS overlays" >&2
    exit 1
}

mkdir -p "$OUT_DIR"
RAW_IMG="$OUT_DIR/microg-${VERSION}.erofs"
ZST_IMG="${RAW_IMG}.zst"

mkfs.erofs -zlz4hc,9 -T 0 --all-root "$RAW_IMG" "$STAGING_DIR"
SHA256="$(sha256sum "$RAW_IMG" | awk '{print $1}')"
zstd -19 --rm -f "$RAW_IMG" -o "$ZST_IMG"

cat >"$OUT_DIR/microg-${VERSION}.overlay.json" <<EOF
{
  "id": "microg-${VERSION}",
  "name": "microG GmsCore (Open Source)",
  "kind": "micro_g",
  "version": "${VERSION}",
  "sha256": "${SHA256}",
  "artifact": "$(basename "$ZST_IMG")"
}
EOF

echo "Built open-source microG overlay: $ZST_IMG (sha256=$SHA256)"
