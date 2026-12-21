# Changelog

All notable changes to **CosmoDroid** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added — Phase 1 (Hypervisor Engine, Image Downloader & Orchestrator Daemon)
- Added async `QMP` JSON client (`cosmodroid-hypervisor::qmp`) with capability handshake, async event filtering, `query-status`, `stop`, `cont`, `system_powerdown`, and `quit`.
- Added `qemu-img` Copy-on-Write `userdata.qcow2` disk creation, instant backing-file cloning, and JSON inspection (`cosmodroid-hypervisor::disk`).
- Added runtime GPU backend resolution & fallback chain (`cosmodroid-hypervisor::gpu`) and full `QemuBackend` process/socket lifecycle manager (`cosmodroid-hypervisor::qemu`) with `virtio-fs` and `passt` networking support.
- Added production `HttpImageManager` (`cosmodroid-image::downloader`) supporting remote/local JSON catalogs, HTTP `Range` resume, streaming `zstd` decompression, SHA-256 verification, and atomic `manifest.json` persistence.
- Added new `cosmodroid-daemon` crate & standalone binary (`cosmodroid-daemon`) implementing the Unix-socket `MessagePack` orchestrator server, event broadcast bus, and reusable `DaemonClient`.
- Extended `cosmodroid` CLI with `daemon status`, `image list|catalog|pull|verify`, and `instance dry-run|start|stop|pause|resume`.

### Added — Phase 0 (Foundation & Diagnostics)
- Initialized 10-crate Rust 2024 Cargo workspace under `GPL-3.0-or-later` with `unsafe_code = "forbid"` and strict Clippy pedantic lints.
- Added `cosmodroid-core`: XDG directory layout (`CosmoDroidPaths`), built-in Android device profiles, `ImageManifest`, `InstanceConfig`, and atomic `.ron` `ConfigRepository` with automatic `vsock_cid` allocation.
- Added `cosmodroid-proto`: Length-prefixed `MessagePack` framing and typed RPC protocols for both Host <-> Android Guest Agent (`virtio-vsock`) and UI/CLI <-> Orchestrator Daemon (Unix socket).
- Added `cosmodroid-doctor`: Linux host diagnostics for CPU virtualization, `/dev/kvm`, `/dev/vhost-vsock`, RAM, free disk space, hardware groups (`kvm`/`render`/`video`), DRM GPUs, DRI render nodes, Vulkan ICDs, QEMU 9.2+ (`Venus`), `qemu-img`, `crosvm`, `virtiofsd`, `passt`/`pasta`, Wayland/COSMIC theme config, and PipeWire.
- Added `cosmodroid-hypervisor`, `cosmodroid-image`, `cosmodroid-store`, `cosmodroid-input`, `cosmodroid-guest-agent`, and `cosmodroid-ui` Phase 0 contracts and core unit-tested logic.
- Added `cosmodroid` CLI (`doctor [--json] [--strict]`, `paths [--init]`, `config show|init`, `instance list|create|show|delete`, `profiles`, `keymap-template`).
- Added Linux packaging templates (`70-cosmodroid.rules`, `.desktop`, AppStream `metainfo.xml`, `cosmodroid-daemon.service`), `deny.toml`, `justfile`, `SECURITY.md`, and GitHub CI/Issue/PR templates.
