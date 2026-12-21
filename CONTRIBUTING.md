# Contributing to CosmoDroid

Thank you for your interest in contributing to **CosmoDroid**!

## Open-Source & Licensing Policy (Important)

CosmoDroid is licensed under **GPL-3.0-or-later**. To keep the repository legally clean and redistributable on Flathub and Linux distribution repositories:

1. **No Proprietary Binaries:** Never commit Google Play Services (GApps), `libhoudini`, `libndk_translation`, proprietary APKs, or pre-built Android `.img`/`.iso`/`.erofs` blobs into this repository.
2. **Modular Overlays Only:** Any third-party compatibility layer must remain strictly optional and user-initiated outside the base open-source repository.
3. **No `unsafe` Rust by Default:** The workspace sets `unsafe_code = "forbid"`. If a low-level FFI crate (such as DMA-BUF/Wayland bindings in Phase 2+) genuinely requires `unsafe`, it must be isolated to a dedicated, audited helper module with explicit safety documentation.

## Development Workflow

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

All pull requests must pass formatting, strict Clippy lints, and the full workspace test suite.
