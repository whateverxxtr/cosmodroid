# CosmoDroid v1.0.0 — Testing Matrix, Packaging & GitHub Auto-Update Guide

## 1. Hardware & Desktop Test Matrix

Run `cosmodroid doctor` and `cosmodroid bench --markdown` on each target environment to produce a paste-ready verification table for GitHub Issues and release checklists.

| Tier | GPU Hardware | Recommended Engine & Backend | Verification Targets |
| :--- | :--- | :--- | :--- |
| **Tier A (Primary)** | AMD Radeon (RDNA2/3/4, Mesa `radv` + Venus) | `QEMU 9.2+` + `VirtIO-GPU Venus` (Zero-Copy `DMA-BUF`) | COSMIC Wayland (Pop!_OS 24.04+), 120 FPS viewport, Keymapper WASD + FPS pointer lock |
| **Tier A (Primary)** | Intel Iris Xe / Arc (Mesa `anv` + Venus) | `QEMU 9.2+` + `VirtIO-GPU Venus` | COSMIC & GNOME Wayland, `DMA-BUF` resize, Single-App `VirtualDisplay` |
| **Tier A (NVIDIA)** | NVIDIA RTX (Proprietary Vulkan WSI) | `crosvm` + `gfxstream` (or QEMU VirGL fallback) | `cosmodroid instance configure <name> --hypervisor crosvm --gpu gfxstream`, Eco-Mode, Sync |
| **Tier B (Fallback)** | Older Mesa OpenGL ES GPUs | `QEMU` + `VirGL` | Standard 60 FPS gameplay, F-Droid & Play Store install |
| **Tier C (Headless/CI)** | No physical GPU / VM without nested GPU | `SwiftShader` / `Lavapipe` | CLI/Daemon smoke tests, `cosmodroid bench`, mock guest-agent tests |

### Desktop Compositor Matrix
- **COSMIC Desktop (Pop!_OS 24.04+ / Fedora COSMIC / Arch COSMIC):** Native `libcosmic` live theme sync (dark/light, accent colors, frosted glass, corner radii), `zwp_pointer_constraints_v1` FPS pointer lock, `.desktop` app shortcuts, `org.freedesktop.Notifications` bridge.
- **GNOME Wayland & KDE Plasma 6 Wayland:** Standalone `libcosmic` theme fallback, Wayland pointer constraints, PipeWire audio, XDG Desktop Portals inside Flatpak.

---

## 2. Building Linux Packages Locally

### Prerequisites
```bash
cargo build --release --workspace --locked
```

### Debian / Ubuntu / Pop!_OS (`.deb`)
```bash
./packaging/deb/build-deb.sh 1.0.0 target/release dist
sudo apt install ./dist/cosmodroid_1.0.0_amd64.deb
```

### Portable `.zip` (Self-Updater), `.tar.zst` & All-in-One Offline Bundle
```bash
# Lightweight binaries + completions + desktop/systemd/udev + SHA256SUMS
./packaging/offline-bundle/build-offline-bundle.sh --bin-dir target/release --out-dir dist

# Optional: include a pre-built Android EROFS image folder for air-gapped USB install
./packaging/offline-bundle/build-offline-bundle.sh \
  --bin-dir target/release \
  --out-dir dist \
  --erofs-dir /path/to/aosp-15-erofs-bundle
```

### Flatpak (Flathub & COSMIC Store)
```bash
flatpak-builder --user --install --force-clean build-dir \
  packaging/flatpak/io.github.cosmodroid.CosmoDroid.yml
```

### Fedora RPM & Arch AUR
- **RPM:** `rpmbuild -ba packaging/rpm/cosmodroid.spec`
- **Arch Linux:** `cd packaging/aur && makepkg -si`

---

## 3. GitHub Hosting & Automatic Self-Updates

CosmoDroid includes a built-in **GitHub Releases Self-Updater** (`cosmodroid-updater`) so that whenever you push changes and publish a new version tag on your GitHub repository, installed copies of CosmoDroid can detect, verify (`SHA256SUMS` + optional `Ed25519` `SHA256SUMS.sig`), and atomically update themselves.

### Step A — Push Your Repository to GitHub
```bash
git remote add origin https://github.com/<OWNER>/<REPO>.git
git push -u origin main
```

### Step B — Point CosmoDroid to Your GitHub Repository (Once)
- **CLI:**
  ```bash
  cosmodroid update set-repo <OWNER>/<REPO>
  ```
- **COSMIC UI:** Open **Ayarlar & Sistem → GitHub Sürüm Güncelleyici** (or Step 4 of the Onboarding Wizard), enter `<OWNER>/<REPO>`, and click **Depoyu Kaydet**.

### Step C — Publishing Updates on GitHub
Whenever you make changes on GitHub and want users' apps to update:
1. Bump `version` in root `Cargo.toml` (e.g. `1.0.0` → `1.0.1`) and commit on `main`.
2. Tag and push the release:
   ```bash
   git tag -a v1.0.1 -m "CosmoDroid v1.0.1"
   git push origin main --tags
   ```
3. `.github/workflows/release.yml` automatically runs `fmt` + `clippy` + `test`, builds all Linux binaries, generates `cosmodroid-linux-x86_64.zip`, `cosmodroid-linux-x86_64.tar.zst`, `cosmodroid_1.0.1_amd64.deb`, and `SHA256SUMS`, and publishes the GitHub Release.
4. *(Optional cryptographic signing)* Add a 32-byte hex Ed25519 private key as repository secret `COSMODROID_RELEASE_SIGNING_KEY_HEX` to also publish `SHA256SUMS.sig`; clients verify it when `COSMODROID_RELEASE_PUBKEY_HEX` is set.

### Step D — Updating Installed CosmoDroid Clients
- **CLI:**
  ```bash
  cosmodroid update check
  cosmodroid update apply
  ```
- **COSMIC UI:** Click the **"Güncelleme: v1.0.1"** badge in the header bar (or **Ayarlar & Sistem → Güncelle ve Atomik Uygula**).
- **Flatpak note:** Inside a Flatpak sandbox (`/.flatpak-info`), CosmoDroid notifies you of the new version and directs you to COSMIC Store or `flatpak update io.github.cosmodroid.CosmoDroid`.

---

## 4. Support Bundles, Backups & Shell Completions

```bash
# Configure user systemd service + COSMIC .desktop launcher (and view sudo KVM/udev fix script)
cosmodroid setup --apply-user
cosmodroid setup --print-privileged-fix

# Export a privacy-redacted diagnostic bundle (excludes play_session.json, masks $HOME & emails)
cosmodroid support-bundle

# Export / restore portable config, keymaps & instance metadata
cosmodroid backup export --out ./my-cosmodroid-backup.zip --include-snapshots
cosmodroid backup import ./my-cosmodroid-backup.zip

# Install shell completions
cosmodroid completions bash > ~/.local/share/bash-completion/completions/cosmodroid
cosmodroid completions zsh  > ~/.zfunc/_cosmodroid
cosmodroid completions fish > ~/.config/fish/completions/cosmodroid.fish
```
