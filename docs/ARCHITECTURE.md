# CosmoDroid Architecture Specification

## 1. Design Goals

- **VM-first, Non-Waydroid:** Full KVM virtualization (`QEMU 9.2+` initially, `crosvm` in Phase 7) with VirtIO paravirtualized devices (`virtio-gpu`, `virtio-vsock`, `virtio-input`, `virtio-snd`, `virtio-fs`, `virtio-blk`).
- **COSMIC Native UX:** Built directly on `libcosmic` (Rust / `iced`) for live COSMIC theme synchronization (dark/light, accent color, corner radius, frosted glass) while remaining portable across Wayland compositors.
- **Zero-Installer Boot:** Read-only `system.erofs` + `vendor.erofs` downloaded on first launch, paired with per-instance Copy-on-Write `userdata.qcow2` disks.

## 2. Host <-> Guest Wire Protocol (`cosmodroid-proto`)

Communication runs over `virtio-vsock` (default guest port `5500`, guest CID `>= 3`).

### Frame Format

```text
+-----------------------+----------------------------------------+
| Length (4 bytes BE)   | MessagePack-encoded Envelope payload   |
| u32 (<= 16 MiB)       | { id: u64, payload: Request|Response|Event } |
+-----------------------+----------------------------------------+
```

### Correlation Rules

- Requests carry a monotonically increasing `id > 0`; the guest agent echoes the same `id` in its `Response`.
- Unsolicited guest notifications (`AgentReady`, `ForegroundAppChanged`, `NotificationPosted`, `InstallProgress`, `ClipboardChanged`) use `id = 0` with `Payload::Event`.
- `Handshake` negotiates `PROTOCOL_VERSION` (currently `1`) before any operational command is issued.

## 3. GPU Acceleration Selection (`cosmodroid-doctor`)

| Host Hardware | Preferred Backend | Rationale |
| :--- | :--- | :--- |
| AMD (`amdgpu`) / Intel (`i915`, `xe`) + Vulkan ICD + QEMU >= 9.2 | **Venus (`virtio-gpu-gl`, `venus=true`)** | Upstream Vulkan paravirtualization with Mesa RADV/ANV |
| NVIDIA Proprietary (`nvidia`) + Vulkan ICD | **gfxstream (`virtio-gpu-rutabaga`)** | Avoids VirGL/DMA-BUF compatibility issues on proprietary NVIDIA drivers |
| Mesa without Vulkan or QEMU < 9.2 | **VirGL (`virtio-gpu-gl`)** | Broad OpenGL ES 3.x acceleration fallback |
| Headless / inaccessible `/dev/dri/renderD*` | **SwiftShader** | Safe CPU rendering fallback |

## 4. UI / CLI <-> Orchestrator Daemon IPC (`cosmodroid-proto::daemon`)

The `libcosmic` UI and `cosmodroid` CLI communicate with `cosmodroid-daemon` over `$XDG_RUNTIME_DIR/cosmodroid/daemon.sock` using the same length-prefixed `MessagePack` framing (`DaemonEnvelope`, `DAEMON_PROTOCOL_VERSION = 1`).

- **Control RPCs:** `ListInstances`, `CreateInstance`, `DeleteInstance`, `StartInstance`, `StopInstance`, `PauseInstance`, `ResumeInstance`, `DownloadImage`, `SearchStore`, `InstallApp`, `LaunchApp`.
- **Streaming Events (`id = 0`):** `InstanceStateChanged`, `ImageDownloadProgress`, `AppInstallProgress`, `AndroidNotification`, `ForegroundPackageChanged`.

## 5. Persistent Storage Layout (`.ron`)

- Global settings: `~/.config/cosmodroid/config.ron` (`GlobalConfig`)
- Keymapper profiles: `~/.config/cosmodroid/keymaps/<package_name>.ron` (`KeymapProfile`)
- Read-only base images: `~/.local/share/cosmodroid/images/<image_id>/` (`system.erofs`, `vendor.erofs`, `vmlinuz`, `initrd.img`)
- Per-instance metadata & CoW disk: `~/.local/share/cosmodroid/instances/<uuid>/instance.ron` + `userdata.qcow2`
- All `.ron` writes are atomic (`write .ron.tmp` -> `rename`).

