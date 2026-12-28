# CosmoDroid AOSP x86_64 EROFS Image & Modular Overlay Pipeline

CosmoDroid replaces multi-gigabyte installer `.iso` bundles with **pre-built, read-only `EROFS` partitions** (`system.erofs` + `vendor.erofs`) paired with a direct-boot KVM/VirtIO kernel (`vmlinuz` + `initrd.img`) and per-instance Copy-on-Write `userdata.qcow2` overlays.

## 1. Distribution Channels

1. **First-Launch Online Streaming (Default):**
   - `cosmodroid-image::HttpImageManager` downloads `zstd`-compressed artifacts (`*.zst`) with HTTP `Range` resume, decompresses on the fly, verifies uncompressed `SHA-256` digests, and persists `manifest.json` under `~/.local/share/cosmodroid/images/<image_id>/`.
2. **Offline All-in-One EROFS Bundle:**
   - Portable directory containing `manifest.json` plus raw or `.zst` artifacts.
   - Users without internet access import it in one command without any Android setup wizard:
     ```bash
     cosmodroid image import-offline ./cosmodroid-aosp-15-bundle/
     ```

## 2. Building an AOSP 15/16 x86_64 VirtIO Image

Device tree templates live under `image-builder/device/cosmodroid/x86_64/` and the Linux 6.12+ VirtIO kernel config fragment lives at `image-builder/kernel/cosmodroid_virtio_defconfig`.

Key highlights:
- **16 KB page alignment readiness:** `PRODUCT_MAX_PAGE_SIZE_SUPPORTED := 16384` for Android 15/16 Google Play compliance.
- **Zero telephony bloat:** Minimal desktop/tablet profile with freeform windowing (`android.software.freeform_window_management.xml`).
- **VirtIO-GPU + Zero-ADB:** Mesa `Venus` Vulkan / `VirGL` / `gfxstream` drivers and static `cosmodroid-guest-agent` listening on `AF_VSOCK` port `5500`.

After building `vmlinuz`, `initrd.img`, `system.erofs`, and `vendor.erofs`, package a verifiable release with:

```bash
COSMODROID_BIN=./target/release/cosmodroid \
  ./image-builder/scripts/package-release.sh ./raw-out ./release-dist aosp-15-x86_64 0.5.0
```

## 3. Modular Read-Only Overlays (`microG` & Optional Translators)

To keep the CosmoDroid repository and base image **100% open-source (`GPL-3.0-or-later`)**, optional layers are never baked into `system.erofs`. Instead, `OverlayManager` stores verified `.erofs` overlays under `~/.local/share/cosmodroid/overlays/` and `QemuBackend` attaches enabled overlays as extra read-only `virtio-blk` drives (`/dev/block/vdd`, `/dev/block/vde`, ...) alongside `androidboot.cosmodroid.overlays=<ids>`.

```bash
# Install an open-source microG overlay (or user-provided ARM translator overlay)
cosmodroid overlay install microg-0.3.6 --kind microg --file ./microg-0.3.6.erofs.zst
cosmodroid overlay list
cosmodroid overlay disable microg-0.3.6
cosmodroid overlay enable microg-0.3.6
```
