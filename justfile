# CosmoDroid developer task runner (https://github.com/casey/just)

default:
    @just --list

# Format all crates
fmt:
    cargo fmt --all

# Check formatting, strict Clippy lints, and run all workspace tests
check:
    cargo fmt --all -- --check
    cargo clippy --workspace --all-targets -- -D warnings
    cargo test --workspace

# Run unit and integration tests
test:
    cargo test --workspace

# Run host hardware & COSMIC readiness diagnostics
doctor:
    cargo run -p cosmodroid-cli -- doctor

# Run host diagnostics as JSON
doctor-json:
    cargo run -q -p cosmodroid-cli -- doctor --json

# Launch the background VM orchestrator daemon
daemon:
    cargo run -p cosmodroid-daemon

# Launch the COSMIC-native desktop UI (libcosmic)
ui:
    cargo run -p cosmodroid-ui

# Build rustdoc API documentation for all workspace crates
doc:
    cargo doc --workspace --no-deps

# Verify dependency licenses and advisories (requires `cargo install cargo-deny`)
deny:
    cargo deny check

# Print udev rule installation instructions for KVM / vhost-vsock / DRI access
udev-help:
    @echo "Install CosmoDroid udev rules:"
    @echo "  sudo install -Dm644 packaging/udev/70-cosmodroid.rules /etc/udev/rules.d/70-cosmodroid.rules"
    @echo "  sudo udevadm control --reload-rules && sudo udevadm trigger"
