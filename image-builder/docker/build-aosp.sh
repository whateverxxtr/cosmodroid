#!/usr/bin/env bash
# Reproducible container wrapper to build the CosmoDroid AOSP 15/16 x86_64 EROFS image,
# Linux 6.12+ VirtIO kernel, static cosmodroid-guest-agent, and optional Ed25519-signed bundle.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

ENGINE="${CONTAINER_ENGINE:-}"
if [[ -z "${ENGINE}" ]]; then
    if command -v podman >/dev/null 2>&1; then
        ENGINE="podman"
    elif command -v docker >/dev/null 2>&1; then
        ENGINE="docker"
    else
        echo "error: neither podman nor docker found in PATH" >&2
        exit 1
    fi
fi

IMAGE_TAG="cosmodroid-aosp-builder:latest"
AOSP_DIR="${AOSP_DIR:-${REPO_ROOT}/.cache/aosp-src}"
KERNEL_DIR="${KERNEL_DIR:-${REPO_ROOT}/.cache/linux-virtio}"
OUT_DIR="${OUT_DIR:-${REPO_ROOT}/dist/aosp-15-x86_64}"
AOSP_BRANCH="${AOSP_BRANCH:-android-15.0.0_r5}"
KERNEL_BRANCH="${KERNEL_BRANCH:-linux-6.12.y}"
SIGN_KEY="${SIGN_KEY:-}"
BUILD_ONLY_IMAGE=0

while [[ $# -gt 0 ]]; do
    case "$1" in
        --aosp-dir) AOSP_DIR="$2"; shift 2 ;;
        --kernel-dir) KERNEL_DIR="$2"; shift 2 ;;
        --out) OUT_DIR="$2"; shift 2 ;;
        --aosp-branch) AOSP_BRANCH="$2"; shift 2 ;;
        --kernel-branch) KERNEL_BRANCH="$2"; shift 2 ;;
        --sign-key) SIGN_KEY="$2"; shift 2 ;;
        --build-container-only) BUILD_ONLY_IMAGE=1; shift ;;
        *)
            echo "usage: $0 [--aosp-dir DIR] [--kernel-dir DIR] [--out DIR] [--aosp-branch TAG] [--kernel-branch BRANCH] [--sign-key KEY] [--build-container-only]" >&2
            exit 2
            ;;
    esac
done

echo "==> Building container image ${IMAGE_TAG} using ${ENGINE}"
"${ENGINE}" build -f "${SCRIPT_DIR}/Dockerfile.aosp" -t "${IMAGE_TAG}" "${REPO_ROOT}"

if [[ "${BUILD_ONLY_IMAGE}" -eq 1 ]]; then
    echo "Container image built successfully: ${IMAGE_TAG}"
    exit 0
fi

mkdir -p "${AOSP_DIR}" "${KERNEL_DIR}" "${OUT_DIR}"

SIGN_MOUNT_ARGS=()
SIGN_CONTAINER_PATH=""
if [[ -n "${SIGN_KEY}" ]]; then
    SIGN_KEY_ABS="$(realpath "${SIGN_KEY}")"
    SIGN_CONTAINER_PATH="/keys/cosmodroid-release.key"
    SIGN_MOUNT_ARGS=(-v "${SIGN_KEY_ABS}:${SIGN_CONTAINER_PATH}:ro")
fi

echo "==> Launching reproducible AOSP + Linux VirtIO build inside ${IMAGE_TAG}"
"${ENGINE}" run --rm -it \
    -v "${REPO_ROOT}:/workspace/cosmodroid:rw" \
    -v "${AOSP_DIR}:/workspace/aosp:rw" \
    -v "${KERNEL_DIR}:/workspace/kernel:rw" \
    -v "${OUT_DIR}:/workspace/out:rw" \
    "${SIGN_MOUNT_ARGS[@]}" \
    -e "AOSP_BRANCH=${AOSP_BRANCH}" \
    -e "KERNEL_BRANCH=${KERNEL_BRANCH}" \
    -e "SIGN_KEY_PATH=${SIGN_CONTAINER_PATH}" \
    "${IMAGE_TAG}" -lc '
        set -euo pipefail
        echo "[1/4] Building static cosmodroid-guest-agent (x86_64-unknown-linux-musl)"
        cd /workspace/cosmodroid
        cargo build --release -p cosmodroid-guest-agent --target x86_64-unknown-linux-musl
        mkdir -p image-builder/device/cosmodroid/x86_64/prebuilt
        cp target/x86_64-unknown-linux-musl/release/cosmodroid-guest-agent \
           image-builder/device/cosmodroid/x86_64/prebuilt/cosmodroid-guest-agent

        echo "[2/4] Syncing & configuring Linux VirtIO kernel (${KERNEL_BRANCH})"
        if [ ! -d /workspace/kernel/.git ]; then
            git clone --depth=1 --branch "${KERNEL_BRANCH}" \
                https://git.kernel.org/pub/scm/linux/kernel/git/stable/linux.git /workspace/kernel
        fi
        cd /workspace/kernel
        cp /workspace/cosmodroid/image-builder/kernel/cosmodroid_virtio_defconfig arch/x86/configs/
        make LLVM=1 cosmodroid_virtio_defconfig
        make LLVM=1 -j"$(nproc)" bzImage
        cp arch/x86/boot/bzImage /workspace/out/vmlinuz

        echo "[3/4] Syncing AOSP (${AOSP_BRANCH}) and overlaying device/cosmodroid/x86_64"
        cd /workspace/aosp
        if [ ! -d .repo ]; then
            repo init -u https://android.googlesource.com/platform/manifest -b "${AOSP_BRANCH}" --depth=1
        fi
        repo sync -c -j"$(nproc)" --no-tags --no-clone-bundle
        mkdir -p device/cosmodroid
        rsync -a --delete /workspace/cosmodroid/image-builder/device/cosmodroid/x86_64/ device/cosmodroid/x86_64/
        set +u
        source build/envsetup.sh
        lunch cosmodroid_x86_64-trunk_staging-userdebug
        set -u
        m -j"$(nproc)" systemimage vendorimage ramdisk
        cp out/target/product/cosmodroid_x86_64/system.img /workspace/out/system.erofs
        cp out/target/product/cosmodroid_x86_64/vendor.img /workspace/out/vendor.erofs
        cp out/target/product/cosmodroid_x86_64/ramdisk.img /workspace/out/initrd.img

        echo "[4/4] Packaging zstd EROFS release bundle (manifest.json + catalog.json)"
        cd /workspace/cosmodroid
        EXTRA_SIGN=()
        if [ -n "${SIGN_KEY_PATH}" ]; then
            EXTRA_SIGN=(--sign-key "${SIGN_KEY_PATH}")
        fi
        cargo run --release -p cosmodroid-cli -- image build-manifest \
            --id "aosp-15-x86_64" \
            --name "CosmoDroid AOSP 15 x86_64 VirtIO" \
            --android-api 35 \
            --android-version "15" \
            --release-version "0.5.0" \
            --channel stable \
            --kernel /workspace/out/vmlinuz \
            --initrd /workspace/out/initrd.img \
            --system /workspace/out/system.erofs \
            --vendor /workspace/out/vendor.erofs \
            --out /workspace/out/bundle \
            --compress-zstd \
            "${EXTRA_SIGN[@]}"
        echo "==> Done! Bundle available under /workspace/out/bundle"
    '
