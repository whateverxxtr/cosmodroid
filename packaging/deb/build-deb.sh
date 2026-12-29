#!/usr/bin/env bash
# Builds a Debian/Ubuntu/Pop!_OS .deb package for CosmoDroid.
# Usage: ./packaging/deb/build-deb.sh [VERSION] [BIN_DIR] [OUT_DIR]
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
VERSION="${1:-1.1.0}"
BIN_DIR="$(cd "${2:-${ROOT_DIR}/target/release}" && pwd)"
OUT_DIR_RAW="${3:-${ROOT_DIR}/dist}"
mkdir -p "${OUT_DIR_RAW}"
OUT_DIR="$(cd "${OUT_DIR_RAW}" && pwd)"

ARCH_RAW="$(uname -m)"
case "${ARCH_RAW}" in
  x86_64)  DEB_ARCH="amd64" ;;
  aarch64) DEB_ARCH="arm64" ;;
  *)       DEB_ARCH="${ARCH_RAW}" ;;
esac

PKG_ROOT="$(mktemp -d)"
trap 'rm -rf "${PKG_ROOT}"' EXIT

mkdir -p \
  "${PKG_ROOT}/DEBIAN" \
  "${PKG_ROOT}/usr/bin" \
  "${PKG_ROOT}/usr/lib/systemd/user" \
  "${PKG_ROOT}/usr/lib/udev/rules.d" \
  "${PKG_ROOT}/usr/share/applications" \
  "${PKG_ROOT}/usr/share/metainfo" \
  "${PKG_ROOT}/usr/share/icons/hicolor/scalable/apps" \
  "${PKG_ROOT}/usr/share/bash-completion/completions" \
  "${PKG_ROOT}/usr/share/zsh/vendor-completions" \
  "${PKG_ROOT}/usr/share/fish/vendor_completions.d" \
  "${OUT_DIR}"

for bin in cosmodroid cosmodroid-daemon cosmodroid-ui cosmodroid-guest-agent; do
  if [[ ! -f "${BIN_DIR}/${bin}" ]]; then
    echo "error: missing binary ${BIN_DIR}/${bin} (run 'cargo build --release --workspace' first)" >&2
    exit 1
  fi
  install -m755 "${BIN_DIR}/${bin}" "${PKG_ROOT}/usr/bin/${bin}"
done

install -m644 "${ROOT_DIR}/packaging/desktop/io.github.cosmodroid.CosmoDroid.desktop" \
  "${PKG_ROOT}/usr/share/applications/io.github.cosmodroid.CosmoDroid.desktop"
install -m644 "${ROOT_DIR}/packaging/desktop/io.github.cosmodroid.CosmoDroid.metainfo.xml" \
  "${PKG_ROOT}/usr/share/metainfo/io.github.cosmodroid.CosmoDroid.metainfo.xml"
install -m644 "${ROOT_DIR}/crates/cosmodroid-ui/resources/icons/cosmodroid.svg" \
  "${PKG_ROOT}/usr/share/icons/hicolor/scalable/apps/io.github.cosmodroid.CosmoDroid.svg"
sed 's|%h/.local/bin/cosmodroid-daemon|/usr/bin/cosmodroid-daemon|g' \
  "${ROOT_DIR}/packaging/systemd/cosmodroid-daemon.service" \
  > "${PKG_ROOT}/usr/lib/systemd/user/cosmodroid-daemon.service"
chmod 644 "${PKG_ROOT}/usr/lib/systemd/user/cosmodroid-daemon.service"
install -m644 "${ROOT_DIR}/packaging/udev/70-cosmodroid.rules" \
  "${PKG_ROOT}/usr/lib/udev/rules.d/70-cosmodroid.rules"

"${BIN_DIR}/cosmodroid" completions bash > "${PKG_ROOT}/usr/share/bash-completion/completions/cosmodroid"
"${BIN_DIR}/cosmodroid" completions zsh  > "${PKG_ROOT}/usr/share/zsh/vendor-completions/_cosmodroid"
"${BIN_DIR}/cosmodroid" completions fish > "${PKG_ROOT}/usr/share/fish/vendor_completions.d/cosmodroid.fish"

cat > "${PKG_ROOT}/DEBIAN/control" <<EOF
Package: cosmodroid
Version: ${VERSION}
Section: misc
Priority: optional
Architecture: ${DEB_ARCH}
Maintainer: CosmoDroid Contributors <https://github.com/whateverxxtr/cosmodroid>
Homepage: https://github.com/whateverxxtr/cosmodroid
Depends: libc6, libwayland-client0, libxkbcommon0
Recommends: qemu-system-x86, qemu-system-gui, qemu-utils, adb, mesa-vulkan-drivers, pipewire
Description: COSMIC-native, KVM + VirtIO-GPU Android emulator for Linux
 CosmoDroid is an open-source (GPL-3.0-or-later) Android gaming and application
 platform for Linux built with Rust and libcosmic. It runs isolated Android VMs
 over KVM with VirtIO-GPU Venus/gfxstream acceleration, includes a unified
 Google Play & F-Droid store, visual Keymapper & Gamepad engine, Multi-Instance
 Eco-Mode & Sync, and GitHub Releases self-update support.
EOF

cat > "${PKG_ROOT}/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if command -v udevadm >/dev/null 2>&1; then
  udevadm control --reload-rules >/dev/null 2>&1 || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database -q /usr/share/applications >/dev/null 2>&1 || true
fi
exit 0
EOF
chmod 755 "${PKG_ROOT}/DEBIAN/postinst"

DEB_PATH="${OUT_DIR}/cosmodroid_${VERSION}_${DEB_ARCH}.deb"
dpkg-deb --root-owner-group --build "${PKG_ROOT}" "${DEB_PATH}"
echo "Built Debian package: ${DEB_PATH}"
