#!/usr/bin/env bash
# Packages built AOSP x86_64 VirtIO boot/EROFS artifacts into:
#   1. Online First-Launch zstd release artifacts + manifest.json + catalog.json
#   2. Optional Offline All-in-One bundle directory (zero installer ISO needed)
#
# Usage:
#   ./package-release.sh <raw_artifacts_dir> <output_dir> <image_id> <release_version> [base_url]

set -euo pipefail

if [ "$#" -lt 4 ]; then
    echo "usage: $0 <raw_artifacts_dir> <output_dir> <image_id> <release_version> [base_url]" >&2
    exit 1
fi

RAW_DIR="$1"
OUT_DIR="$2"
IMAGE_ID="$3"
RELEASE_VERSION="$4"
BASE_URL="${5:-https://github.com/cosmodroid/cosmodroid-images/releases/download/v${RELEASE_VERSION}}"
COSMODROID_BIN="${COSMODROID_BIN:-cosmodroid}"

for required in vmlinuz initrd.img system.erofs vendor.erofs; do
    if [ ! -f "$RAW_DIR/$required" ]; then
        echo "error: missing required build artifact: $RAW_DIR/$required" >&2
        exit 1
    fi
done

mkdir -p "$OUT_DIR"

"$COSMODROID_BIN" image build-manifest \
    --id "$IMAGE_ID" \
    --name "CosmoDroid AOSP 15 x86_64 VirtIO" \
    --android-version "15" \
    --api-level 35 \
    --release-version "$RELEASE_VERSION" \
    --channel stable \
    --kernel "$RAW_DIR/vmlinuz" \
    --initrd "$RAW_DIR/initrd.img" \
    --system "$RAW_DIR/system.erofs" \
    --vendor "$RAW_DIR/vendor.erofs" \
    --base-url "$BASE_URL" \
    --compress-zstd \
    --out "$OUT_DIR"

echo "Release bundle ready in $OUT_DIR (manifest.json + catalog.json + *.zst)"
