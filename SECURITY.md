# Security Policy

## Scope

Because **CosmoDroid** manages KVM virtual machines, local Unix sockets, `virtio-vsock` RPC streams, and optional user authentication tokens (for personal Google Play library downloads), security issues in any of the following areas are treated as high priority:

- VM escape or unsafe host filesystem exposure (`virtio-fs` path traversal)
- Privilege escalation via udev rules, daemon IPC sockets, or CLI helpers
- Credential leakage in logs, crash reports, or `cosmodroid doctor --json` output
- Unverified image downloads or SHA-256 bypasses in `cosmodroid-image`

## Reporting a Vulnerability

Please **do not** open a public GitHub issue for security vulnerabilities.
Instead, use GitHub's **Private Vulnerability Reporting** ("Security" tab -> "Report a vulnerability") with reproduction steps and affected crate(s). We aim to acknowledge reports within 72 hours.
