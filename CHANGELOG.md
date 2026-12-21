# Changelog

All notable changes to **CosmoDroid** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added — Phase 0 (Foundation & Diagnostics)
- Initialized 10-crate Rust 2024 Cargo workspace under `GPL-3.0-or-later` with `unsafe_code = "forbid"` and strict Clippy pedantic lints.
- Added `cosmodroid-core`: XDG directory layout (`CosmoDroidPaths`), built-in Android device profiles, `ImageManifest`, `InstanceConfig`, and atomic `.ron` `ConfigRepository` with automatic `vsock_cid` allocation.
- Added `cosmodroid-proto`: Length-prefixed `MessagePack` framing and typed RPC protocols for both Host <-> Android Guest Agent (`virtio-vsock`) and UI/CLI <-> Orchestrator Daemon (Unix socket).
- Added `cosmodroid-doctor`: Linux host diagnostics for CPU virtualization, `/dev/kvm`, `/dev/vhost-vsock`, RAM, free disk space, hardware groups (`kvm`/`render`/`video`), DRM GPUs, DRI render nodes, Vulkan ICDs, QEMU 9.2+ (`Venus`), `qemu-img`, `crosvm`, `virtiofsd`, `passt`/`pasta`, Wayland/COSMIC theme config, and PipeWire.
- Added `cosmodroid-hypervisor`, `cosmodroid-image`, `cosmodroid-store`, `cosmodroid-input`, `cosmodroid-guest-agent`, and `cosmodroid-ui` Phase 0 contracts and core unit-tested logic.
- Added `cosmodroid` CLI (`doctor [--json] [--strict]`, `paths [--init]`, `config show|init`, `instance list|create|show|delete`, `profiles`, `keymap-template`).
- Added Linux packaging templates (`70-cosmodroid.rules`, `.desktop`, AppStream `metainfo.xml`, `cosmodroid-daemon.service`), `deny.toml`, `justfile`, `SECURITY.md`, and GitHub CI/Issue/PR templates.
