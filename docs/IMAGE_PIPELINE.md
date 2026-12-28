# CosmoDroid AOSP x86_64 EROFS Image & Modular Overlay Pipeline

CosmoDroid replaces multi-gigabyte installer `.iso` bundles with **pre-built, read-only `EROFS` partitions** (`system.erofs` + `vendor.erofs`) paired with a direct-boot KVM/VirtIO kernel (`vmlinuz` + `initrd.img`) and per-instance Copy-on-Write `userdata.qcow2` overlays.

## 1. Distribution Channels & Incremental Updates

1. **First-Launch Online Streaming & Incremental Updates (Default):**
   - `cosmodroid-image::HttpImageManager` downloads `zstd`-compressed artifacts (`*.zst`) with HTTP `Range` resume, decompresses on the fly, verifies uncompressed `SHA-256` digests, and persists `manifest.json` under `~/.local/share/cosmodroid/images/<image_id>/`.
   - Channel filtering (`stable`, `beta`, `nightly`) and incremental updates (`cosmodroid image updates`) compare per-artifact `SHA-256` digests so unchanged partitions (such as a 900 MiB `system.erofs`) are skipped when only `vmlinuz` or `initrd.img` changes.
   - Unused images can be safely cleaned with `cosmodroid image remove <id>` (blocked while referenced by any instance) or `cosmodroid image prune`.
2. **Offline All-in-One EROFS Bundle (Import & Export):**
   - Portable directory containing `manifest.json`, optional `manifest.json.sig` (`Ed25519`), `catalog.json`, and raw or `.zst` artifacts.
   - Import or export portable bundles in one command:
     ```bash
     cosmodroid image import-offline ./cosmodroid-aosp-15-bundle/ --public-key ./cosmodroid-release.pub
     cosmodroid image export-offline aosp-15-x86_64 --out /media/usb/cosmodroid-bundle --compress-zstd
     ```

## 2. Ed25519 Detached Manifest Signing

Release manifests can be signed with detached `Ed25519` signatures (`manifest.json.sig`) so mirrors and USB bundles remain verifiable end-to-end:

```bash
cosmodroid image keygen --out-dir ./release-keys
cosmodroid image build-manifest --id aosp-15-x86_64 \
  --kernel ./vmlinuz --initrd ./initrd.img \
  --system ./system.erofs --vendor ./vendor.erofs \
  --compress-zstd --sign-key ./release-keys/cosmodroid-release.key \
  --out ./release-dist
cosmodroid image verify aosp-15-x86_64 --public-key ./release-keys/cosmodroid-release.pub
```

## 3. Reproducible AOSP 15/16 x86_64 + Linux 6.12+ VirtIO Container Build

Device tree templates live under `image-builder/device/cosmodroid/x86_64/`, the Linux 6.12+ VirtIO kernel config lives at `image-builder/kernel/cosmodroid_virtio_defconfig`, and the reproducible Docker/Podman build environment lives under `image-builder/docker/`:

```bash
./image-builder/docker/build-aosp.sh --out ./dist/aosp-15-x86_64 --sign-key ./release-keys/cosmodroid-release.key
```

Key guest highlights:
- **16 KB page alignment readiness:** `PRODUCT_MAX_PAGE_SIZE_SUPPORTED := 16384` for Android 15/16 Google Play compliance.
- **Real `overlayfs` Lowerdir Merging & `DeviceProfile` Boot Injection:** `cosmodroid-hypervisor` passes sanitized `cosmodroid.brand/model/manufacturer/device/refresh_hz` properties via `-append`, and `/vendor/bin/cosmodroid-mount-overlays.sh` merges attached read-only `EROFS` overlays onto `/system/priv-app`, `/system/etc/permissions`, and `/vendor/lib64` via `overlayfs` while applying device identity properties.
- **Zero telephony bloat & Zero-ADB:** Minimal desktop/tablet profile with freeform windowing and static `cosmodroid-guest-agent` listening on `AF_VSOCK` port `5500`.

## 4. Modular Read-Only Overlays & CoW Instance Management

To keep the CosmoDroid repository and base image **100% open-source (`GPL-3.0-or-later`)**, optional layers are never baked into `system.erofs`. `OverlayManager` enforces optional Android API bounds (`--min-api` / `--max-api`) and per-instance exclusions (`cosmodroid instance overlay <vm> <overlay> --disable`):

```bash
cosmodroid overlay install microg-0.3.6 --kind microg --min-api 34 --max-api 36 --source ./microg-0.3.6.erofs.zst
cosmodroid overlay list
cosmodroid overlay verify --all
cosmodroid instance clone "Main Gaming" "Second Account"
cosmodroid instance reset "Second Account"
```
