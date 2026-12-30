# Changelog

All notable changes to **CosmoDroid** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [1.5.0] - 2026-12-30

### Added — Stage 4: 60–120 FPS `wgpu` GPU + AMD FidelityFX CAS Shader Engine, QEMU D-Bus Display, Live `F2` Drag-and-Drop Keymapper HUD, Visual Macro Recorder & `F9/F10` Clip Capture
- **Persistent `wgpu` GPU Texture & AMD FidelityFX CAS WGSL Shader (`cosmodroid-ui::cas_shader`, `cosmodroid-ui::views::instances`)**:
  - Replaced per-frame image atlas churn with a persistent VRAM `wgpu::Texture` uploaded directly via `queue.write_texture` only when frame sequence advances, paired with an authentic 5-tap **AMD FidelityFX Contrast Adaptive Sharpening (CAS)** WGSL fragment shader (`0%`, `35%`, `65%`, `95%` live in-game toggle, zero `unsafe` code).
- **60–120 FPS Pipelined Display Engine & QEMU `org.qemu.Display1` D-Bus Bridge (`cosmodroid-ui::dbus_display`, `cosmodroid-ui::vnc_client`, `cosmodroid-hypervisor::qemu`)**:
  - Added pipelined RFB update requests with live-adjustable `60 / 90 / 120 FPS` atomic pacing (`GlobalConfig::target_fps`).
  - Added a pure safe-Rust QEMU `org.qemu.Display1.Listener` peer D-Bus display bridge (`Scanout`, `Update`, `ScanoutDMABUF`, `UpdateDMABUF`, `Mouse`, `Keyboard`) over a dedicated `RegisterListener` socketpair, plus QEMU `-display help` probing (`has_dbus_display`) and automatic fallback to embedded `egl-headless` GL/RFB if a host QEMU build omits D-Bus display.
- **Live In-Game `F2` Transparent Drag-and-Drop Keymapper HUD, Dynamic Crosshair & MOBA Right-Click Move (`cosmodroid-ui::viewport_hud`, `cosmodroid-ui::viewport_widget`, `cosmodroid-input`)**:
  - Added a transparent interactive HUD stacked directly over the GPU viewport displaying glowing circular keycaps, WASD joystick ring, MOBA skillshot halos, live FPS/CAS/Clip telemetry pill, and a dynamic center FPS crosshair (`F1`).
  - Pressing **`F2`** activates live drag-and-drop HUD editing directly on top of the running game (repositioning any button in real time with opacity presets `%35 / %72 / %100` and quick `+ Tuş / + WASD / + FPS / + MOBA` buttons).
  - Added live keyboard/mouse execution for WASD D-Pad steering, Tap/Skill/Swipe/Macro hotkeys, and **MOBA Right-Click Move** (`KeymapProfile::moba_right_click_move`).
- **Curated 120 FPS Game Profiles & Visual Macro Recorder (`cosmodroid-input::game_presets`, `cosmodroid-input::macro_recorder`)**:
  - Shipped 7 curated 120 FPS presets (`Brawl Stars`, `PUBG Mobile`, `Call of Duty: Mobile`, `Free Fire MAX`, `Mobile Legends`, `Genshin Impact`, `Roblox`) with automatic game-launch activation (`auto_apply_game_profile = true`).
  - Added a live **Visual Macro Recorder & Loop Scheduler** capturing real viewport taps, swipes, and delays with `1× / 3× / 5× / 10×` loop playback and 1-click `.ron` profile saving.
- **Instant `F9` Screenshot & Rolling 30-Second `F10` Clip Recorder (`cosmodroid-ui::media_capture`, `cosmodroid-daemon`)**:
  - Added a zero-dependency pure safe-Rust RFC 2083 PNG encoder for `<20 ms` **`F9`** screenshots (`~/Videos/CosmoDroid/Screenshots/`) with ADB `screencap -p` daemon fallback (`DaemonRequest::CaptureScreenshot`).
  - Added a memory-capped rolling 30-second replay ring buffer powering **`F10`** H.264 `.mp4` clip export (`~/Videos/CosmoDroid/Clips/` via `ffmpeg`, with safe PNG keyframe fallback when `ffmpeg` is absent).

## [1.4.0] - 2026-12-30

### Added — Stage 3: 2-Second VM Instant Resume, Background Eco-Sleep & COSMIC Tray, Live Android Notifications, PipeWire Duplex Mic & V4L2 USB Webcam
- **2-Second VM Instant Resume & Eco-Sleep Fallback (`cosmodroid-hypervisor`, `cosmodroid-daemon`, `cosmodroid-ui`)**:
  - Added QEMU QMP disk hibernation (`migrate file:resume.vmstate`) paired with hardware-fingerprinted metadata (`resume.meta.ron`) and `-incoming file:` + `wait_incoming_migrate` + `resume` on next launch, with automatic cold-boot fallback if hardware/config changes or a restore fails.
  - Added automatic `<100 ms` QMP `stop`/`cont` Eco-Sleep (`InstanceState::Paused`, 0% CPU / 0 FPS) fallback whenever an active VirGL/Venus GPU driver carries a QEMU disk-migration blocker, plus 1-click **`Uyku (2 sn)`**, **`2 sn Uyandır`**, **`Uyku Sil`** controls in the header, side rail, and Settings.
- **Background Eco-Sleep & Native COSMIC System Tray (`cosmodroid-daemon::tray`, `cosmodroid-ui::stage3_tasks`)**:
  - Implemented a zero-dependency pure safe-Rust `org.kde.StatusNotifierItem` D-Bus service over `zbus` registering with `org.kde.StatusNotifierWatcher` in COSMIC's top Status Area, showing live engine status (`Aktif`, `Eco-Uyku`, `2 sn Hazır`) and bringing CosmoDroid back on click.
  - Added automatic focus-loss Eco-Sleep / focus-gain instant wake and background Eco-Sleep on window close (`background_eco_sleep_on_close = true`) so closing or minimizing the UI keeps apps ready at ~0% CPU.
- **Live Android -> COSMIC Desktop Notification Bridge & Notification Drawer (`cosmodroid-daemon::notifications`, `cosmodroid-daemon::adb_bridge`, `cosmodroid-ui`)**:
  - Added non-blocking background `dumpsys notification --noredact` polling that suppresses boot-time backlog noise, extracts real cached app PNG icons, and forwards new Android notifications to `org.freedesktop.Notifications` with clickable **`CosmoDroid'da Aç`** actions (`ActionInvoked` D-Bus listener -> jumps straight to that app's tab).
  - Added a header **`Bildirim (N)`** button and COSMIC Context Drawer (`ContextPage::Notifications`) listing recent guest notifications with 1-click app opening and clear controls.
- **PipeWire 48 kHz Duplex Microphone, Live Audio Mute & V4L2 USB Webcam Passthrough (`cosmodroid-daemon::media_hw`, `cosmodroid-hypervisor::qemu`, `cosmodroid-ui::views::settings`)**:
  - Upgraded QEMU audio args to 48 kHz PipeWire duplex (`out` stereo + `in` mono) with a per-instance privacy toggle (`enable_microphone`) switching cleanly between `hda-duplex` and output-only `hda-output`.
  - Connected the live **`Ses Açık / Sessiz`** toggle to real `DaemonRequest::SetGuestAudioMute` (host `pactl` per-VM-PID sink-input mute + ADB guest media mute fallback).
  - Added a pure safe-Rust `/sys/class/video4linux` USB UVC webcam scanner (`enumerate_v4l2_webcams`), `qemu-xhci` + `usb-host` passthrough, live QMP `device_add`/`device_del` webcam hot-plugging, and a **Ses, Mikrofon, Kamera & COSMIC Sistem Tepsisi** settings card with **`Donanımı Tara`**.

## [1.3.0] - 2026-12-30

### Added — Stage 2: BlueStacks-Style App Tabs, Zero Android Desktop, Dynamic `wm size`, Turkish IME & Drag-and-Drop Bridge
- **BlueStacks-Style Top Application Tab Strip (`cosmodroid-ui::views::app_tabs`)**:
  - Added a persistent top tab bar (`Uygulamalarım`, `Mağaza`, plus live running Android application tabs with extracted mini icons, instant tab switching, and `×` close buttons that gracefully force-stop the app via `DaemonRequest::StopApp` and return to the next open tab or `Uygulamalarım`).
  - Removed redundant card chrome above the embedded Android canvas so active apps run edge-to-edge in a true full-bleed COSMIC layout, paired with a collapsible slim side rail (`Daralt »` / `«`).
- **Zero Android Desktop Auto-Return Guard (`cosmodroid-daemon`, `cosmodroid-ui`, `cosmodroid-core`)**:
  - Added non-blocking background foreground-package probing (`dumpsys activity activities` / `dumpsys window`) exposed on `InstanceSummary.foreground_package` and an Android launcher classifier (`is_android_launcher_package`).
  - When an app exits back to the Android launcher (with a 6-second launch grace period and `hide_android_desktop = true`), `CosmoDroid` automatically returns to `Uygulamalarım` so users never get stranded on a bare Android home screen. Advanced users can still open the raw Android desktop on demand via **Ayarlar → Android Masaüstünü Aç (Gelişmiş)**.
- **Dynamic Edge-to-Edge Resolution (`wm size` / `wm density`)**:
  - Added `DaemonRequest::ResizeGuestDisplay` (`adb_bridge::set_display_geometry`) with clamped even-pixel geometry and automatic immersive re-application.
  - `CosmoDroid` automatically fits guest resolution on first app launch, on Portrait/Landscape orientation toggle, on side-toolbar collapse/expand, via the 1-click **`Ekrana Sığdır`** button, and on debounced host window resize (`>= 64px` / `1.5s`).
- **Native Turkish Keyboard Unicode IME & Host Clipboard Paste (`Ctrl+V`)**:
  - Extended `AndroidViewportWidget` (`ViewportInputEvent::UnicodeText` & `PasteFromHost`) and added `DaemonRequest::InputGuestText` (`adb_bridge::input_unicode_text`) so Turkish characters (`ğ, Ğ, ü, Ü, ş, Ş, ı, İ, ö, Ö, ç, Ç`) and `Ctrl+V` / **`Yapıştır`** pastes (`wl-paste` / `xclip` / `xsel`) work seamlessly inside Android without being dropped by QEMU's US-QWERTY VNC scancode table.
- **Drag-and-Drop File & `.apk/.xapk` Bridge**:
  - Added `DaemonRequest::PushFileToGuest` (`adb_bridge::push_file_and_scan`) pushing dropped images, videos, and documents to `/sdcard/Download/CosmoDroid/` with automatic Android MediaScanner indexing, while dropped `.apk`/`.xapk`/`.apkm`/`.apks` archives install directly with 1 drop and a live drop-zone banner.

## [1.2.0] - 2026-12-29

### Added — Stage 1: Invisible Background Engine, App-First COSMIC Launcher & Real APK Icons
- **Invisible Background Engine (`Auto-Warm`) & Zero-Bar Immersive Mode (`cosmodroid-daemon`, `cosmodroid-ui`)**:
  - `CosmoDroid` now silently warms up the default Android VM in the background on launch (`auto_start_engine_on_launch = true`), auto-creating a default `"CosmoDroid Motoru"` instance if an Android image is installed.
  - Added non-blocking background `sys.boot_completed=1` probing in `Orchestrator` (`InstanceSummary.boot_completed`) that automatically applies `policy_control immersive.full=*`, suppresses Android fullscreen prompts, and disables guest screen sleep on boot so Android status and navigation bars stay hidden.
- **Native COSMIC Launch Splash (GRUB / Boot Masking)**:
  - Raw GRUB menus and Android boot animations are now masked behind a native COSMIC Launch Splash showing the launching app's icon, stage progress, and an optional `"Ekranı Şimdi Göster"` escape hatch (plus `"Gelişmiş: GRUB / ham Android açılış ekranını gizleme"` toggle in Settings).
  - Clicking any app while the engine is stopped or booting automatically wakes the engine and queues the app to launch the moment boot completes.
- **App-First `Uygulamalarım` Launcher, Real APK Icons, `Ctrl+K` Search & Playtime**:
  - Transformed the Library home screen into a clean COSMIC App Launcher featuring a 4-column visual app grid, **Son Oynananlar** recent shelf, **`Ctrl+K`** quick-launch search bar (`Enter` launches top match), and persisted per-app playtime badges (`config.ron`).
  - Added pure safe-Rust APK launcher icon extraction (`zip::ZipArchive` DPI-scored `ic_launcher_round.png` / `ic_launcher.png` + store icon reuse + optional `aapt` localized label extraction) cached under `~/.cache/cosmodroid/guest_icons/`.
  - Moved technical VM lifecycle controls (`Başlat / Durdur / Klonla / Sıfırla / + Yeni Örnek`) out of the home screen into **Ayarlar → Android Motoru & Örnek Yönetimi (Gelişmiş)** and simplified the top header bar with a clean **`Motor: Hazır / Hazırlanıyor`** indicator.

## [1.1.1] - 2026-12-29

### Added — Continuous Auto-Releases on GitHub Push, Live Update Polling & 1-Click Restart
- **Automatic GitHub Releases on Every Push to `main` (`.github/workflows/release.yml`)**:
  - Every commit pushed or edited on `main` automatically runs full CI checks (`rustfmt`, `clippy -D warnings`, `cargo test`), computes the next SemVer version (`Cargo.toml` version if higher, otherwise auto-increments patch from the highest `vX.Y.Z` tag), injects `COSMODROID_BUILD_VERSION`, packages `.zip`, `.tar.zst`, `.deb` and `SHA256SUMS`, and publishes the new GitHub Release (`[skip release]` skips when needed; `concurrency` prevents parallel tag races).
- **Unified Build-Time `APP_VERSION` (`cosmodroid-core::APP_VERSION`)**:
  - Added `cosmodroid-core/build.rs` and `cosmodroid-guest-agent/build.rs` reading `COSMODROID_BUILD_VERSION` (falling back to `CARGO_PKG_VERSION`) and wired `APP_VERSION` across CLI, daemon, UI, updater, image, and store crates so auto-bumped releases match their exact GitHub Release tag without infinite update loops.
- **Live Periodic Polling, Auto-Daemon Restart & 1-Click App Relaunch (`cosmodroid-ui`)**:
  - Added a 5-minute background GitHub Releases poll (`Message::PeriodicSelfUpdateCheck`) alongside startup checks, a 1-click update banner in the Library home view, automatic `cosmodroid-daemon` restart right after atomic binary replacement, and a 1-click **"Yeni Sürümü Başlat (vX.Y.Z)"** relaunch button (`Message::RelaunchApp`) in the header bar, Library banner, and Settings card.
  - Transparently migrates legacy `github_repo = "cosmodroid/cosmodroid"` entries in `config.ron` to `whateverxxtr/cosmodroid`, supports optional `COSMODROID_GITHUB_TOKEN` bearer auth, and fixes AUR/RPM systemd unit `ExecStart` paths.

## [1.1.0] - 2026-12-29

### Added — Embedded Single-Window Android Viewport, BlueStacks-Style In-App Store & Bliss OS ADB Bridge
- **Embedded Interactive Android Screen (Zero Separate QEMU Window)**:
  - `QemuBackend` now defaults to headless-GL (`-display egl-headless -vnc unix:<sock>,share=force-shared` with automatic `-display none` software fallback when `egl-headless` or `/dev/dri/renderD*` is unavailable), eliminating external `QEMU` pop-up windows (`COSMODROID_DISPLAY_MODE=native` remains available as an optional override).
  - Implemented a pure safe-Rust RFB 3.8 client (`cosmodroid-ui::vnc_client`) supporting `Raw`, `CopyRect`, `DesktopSize` dynamic resizing, `RGBA8888` direct streaming, and automatic reconnection, paired with a custom `libcosmic` `AndroidViewportWidget` (`cosmodroid-ui::viewport_widget`) offering aspect-fitted rendering and full mouse click/drag/scroll + X11 keyboard forwarding right inside **"Örnekler & Ekran"**.
- **ADB-over-TCP Fallback Bridge for Bliss OS (`cosmodroid-daemon::adb_bridge`)**:
  - `QemuBackend` forwards localhost TCP port `5555 + (vsock_cid - 10)` to Android guest port `5555` (`hostfwd=tcp:127.0.0.1:<port>-:5555`, pre-checked for port availability).
  - `cosmodroid-daemon` transparently falls back to `adb -s 127.0.0.1:<port>` for `InstallApp`, `InstallLocalApk` (including Split-APKs and OBB files), `UninstallApp`, `ListGuestApps`, `LaunchApp`, `StopApp`, `InjectKeyEvent`, and `SetGuestClipboard` whenever `cosmodroid-guest-agent` is not present inside the image (e.g., Bliss OS `.iso`).
- **BlueStacks-Style Native COSMIC Store & Inline Account Drawer (`cosmodroid-ui::views::store`)**:
  - Redesigned the Store view with a top search bar, `Keşfet` / `Yüklü Uygulamalar` tabs, and a top-right **`Giriş Yap`** / **`Hesap`** button opening the inline `ContextPage::StoreAccount` drawer (offering 1-click **Aurora Store** install from F-Droid, custom Aurora Dispenser anonymous login, and personal Google Play AAS/GSF login — zero external windows).
  - Added a selectable **Featured Hero Banner**, horizontal **Browse By Category** chips (`Tümü`, `Aksiyon`, `Rol Yapma`, `Strateji`, `Gamepad`, `Yarış / Spor`, `Günlük`, `Açık Kaynak`), 3-column visual icon grid with colorful monogram fallbacks + background `IconCache` PNG fetching, and 1-click **`Aç`** launching directly inside the embedded Android viewport.

## [1.0.2] - 2026-12-29

### Fixed & Improved — Bulletproof In-Process ISO Downloader, Multi-Mirror Failover & Stale Daemon Detector
- **Direct In-Process Streaming Download (`cosmodroid-ui`)**: Image downloads now run directly inside `cosmodroid-ui` via `HttpImageManager` with real-time MiB progress, live MiB/s speed, and SHA-256 verification status—eliminating failures caused by an un-restarted older `cosmodroid-daemon` binary running in the background.
- **Multi-Mirror Failover & Automatic `Range` Resume (`cosmodroid-image`)**: Added `mirror_urls` support (`deac-ams`, `netcologne`, `cyfuture` EU/global SourceForge mirrors in `images/catalog.json`), HTTP connect/read timeouts (`25s`/`45s`), and up to 6 automatic retries that rotate mirrors and resume seamlessly from the `.part` byte offset.
- **Embedded Fallback Catalog**: Compiled `images/catalog.json` into `cosmodroid-image` as an automatic fallback when `DEFAULT_CATALOG_URL` is unreachable due to transient DNS/network issues.
- **Direct `.iso` URL Downloads**: Pasting any `http://` or `https://` `.iso` link into the Library input box now downloads and registers it with the same live resumable downloader.
- **Stale Daemon Detection & 1-Click Restart**: `DaemonClient` now exposes `daemon_version` from `HandshakeAck`; when an older daemon process is still running, `cosmodroid-ui` displays a warning banner and a one-click **"Daemon'u Yeniden Başlat"** button (using `pkill -f cosmodroid-daemon` + `systemctl --user restart`, avoiding Linux's 15-char `pkill -x` comm truncation bug).

## [1.0.1] - 2026-12-29

### Fixed & Added — Live Android Image Catalog, Bootable `.iso` Support & Native COSMIC/Wayland QEMU Window
- Hosted a live `images/catalog.json` directly in `whateverxxtr/cosmodroid` and updated `DEFAULT_CATALOG_URL` from the unhosted placeholder domain to `https://raw.githubusercontent.com/whateverxxtr/cosmodroid/main/images/catalog.json`, shipping official SHA-256 verified **Bliss OS 16.9.7 FOSS (Android 13 x86_64 + microG)** out of the box.
- Added `ArtifactRole::BootIso`, single `.iso` local import (`import_offline_bundle` now accepts both a standalone `.iso` file and an `EROFS` bundle directory), cross-filesystem download staging fallback (`EXDEV`), HTML mirror guard, and throttled download progress broadcasts.
- Upgraded `QemuBackend` with full bootable `.iso` + persistent CoW `userdata.qcow2` (`-boot order=cd,menu=on`, `virtio-vga-gl`/`virtio-vga`, USB tablet/keyboard, HDA audio) and runtime probing of `qemu-system-x86_64` display (`gtk`/`sdl`), audio (`pipewire`/`pa`/`alsa`), GPU (`virtio-vga-gl`/`venus`/`rutabaga`), `/dev/vhost-vsock` availability, Wayland socket auto-detection for `systemd --user` services, and `qemu.log` tail diagnostics on early exit.
- Fixed Debian `.deb` packaging so `/usr/lib/systemd/user/cosmodroid-daemon.service` invokes `/usr/bin/cosmodroid-daemon` with `PassEnvironment=WAYLAND_DISPLAY DISPLAY XDG_RUNTIME_DIR` and recommends `qemu-system-gui`.
- Updated `cosmodroid-ui` Library, Onboarding Wizard, and Create Instance drawer to download Bliss OS 16 FOSS in one click and let users select any installed `.iso` or `EROFS` image.

## [1.0.0] - 2026-12-29

### Added — Phase 8 (v1.0.0 Release, GitHub Releases Self-Updater, Packaging, COSMIC Onboarding Wizard, Support Bundles, Backups & Benchmarks)
- Added new `cosmodroid-updater` workspace crate (zero new crates.io dependencies) providing:
  - **GitHub Releases Self-Updater** (`github_updater.rs`): configurable `owner/repo` persisted in `config.ron`, SemVer comparison, Flatpak sandbox detection, `SHA256SUMS` verification, optional `Ed25519` `SHA256SUMS.sig` signature check, pure-Rust `.zip` and `tar --zstd` `.tar.zst` extraction with zip-slip protection, and atomic `.update.tmp` `0755` binary installation.
  - **Privacy-Redacted Support Bundle** (`support_bundle.rs`): exports diagnostics, configs, and logs into a `.zip` while strictly excluding `play_session.json` and redacting home paths, email addresses, and bearer/auth tokens.
  - **Portable Profile Backup & Restore** (`backup.rs`): `SHA-256` manifest-verified `.zip` export/import of `config.ron`, `.ron` keymapper profiles, VM instance metadata, and optional disk snapshots.
  - **Host Setup Helper** (`setup.rs`): atomic user-level `systemd --user` service + COSMIC `.desktop` launcher installation and sanitized copy-pasteable `sudo` KVM/udev fix script generator.
  - **Host Performance Benchmark** (`bench.rs`): deterministic 10-slot Multi-Touch latency (`µs` mean/p99), 1080p `BGRX → RGBA` viewport throughput, sequential EROFS read throughput, and GPU Matrix tier reporter (`--json` & `--markdown`).
- Added Phase 8 CLI commands (`cosmodroid update set-repo|check|apply`, `cosmodroid setup`, `cosmodroid support-bundle`, `cosmodroid bench`, `cosmodroid backup export|import`, and dynamic `cosmodroid completions bash|zsh|fish`).
- Wired `CheckSelfUpdate`, `ApplySelfUpdate`, `ExportSupportBundle` RPCs and `DaemonEvent::AppUpdateAvailable` into `cosmodroid-proto` and `cosmodroid-daemon` (`release_ops.rs`).
- Added COSMIC **Onboarding Wizard** (`ContextPage::OnboardingWizard` in `views/onboarding.rs`), header update notification badge, startup update checking, and **GitHub Sürüm Güncelleyici** + **Sistem Kurulumu, Yedekleme & Hata Raporu** cards in `cosmodroid-ui`.
- Added Linux distribution packaging recipes: Flathub/COSMIC Store Flatpak manifest + optional `Image` Runtime Extension (`packaging/flatpak/`), reproducible Pop!_OS/Ubuntu `.deb` builder (`packaging/deb/build-deb.sh`), Fedora RPM spec (`packaging/rpm/cosmodroid.spec`), Arch AUR (`packaging/aur/PKGBUILD` & `.SRCINFO`), portable All-in-One offline packager (`packaging/offline-bundle/build-offline-bundle.sh`), Flathub-ready v1.0.0 `metainfo.xml`, `docs/TESTING_AND_RELEASE.md`, and automated `.github/workflows/release.yml` CI publishing `.zip`, `.tar.zst`, `.deb`, and `SHA256SUMS` on every `v*.*.*` tag push.

### Added — Phase 7 (Multi-Instance Manager, Eco-Mode, Proportional Sync, Disk Snapshots, Telemetry, Virtual Sensors, Single-App `VirtualDisplay` & `CrosvmBackend`)
- Added `cosmodroid-core::multi_instance` domain models: `EcoModeConfig`/`EcoModePolicy` (`ThrottleFps` & `PauseVm`), fixed-point `GeoLocation` (with built-in city presets) + `SensorSimulationConfig` (GPS, battery, airplane mode), `SyncSessionConfig` with bounded deterministic human-like `jitter_ms` and `scale_touch_coordinate` proportional resolution mapping, `InstanceLayoutPreset` (`2x2`, `3x2`, `MainAndSide`, `Cascade`), `InstanceSnapshotInfo`, and `evaluate_resource_budget` OOM guard.
- Enhanced `cosmodroid-doctor` with `crosvm --version` and `crosvm run --help` `gfxstream`/Venus probing, `HostReport` `crosvm_available` / `crosvm_supports_gfxstream` / `total_host_ram_mib` fields, and `recommend_hypervisor` pairing NVIDIA + `gfxstream` with `crosvm`.
- Implemented `CrosvmBackend` (`cosmodroid-hypervisor::crosvm`) and `MultiHypervisorBackend` enabling side-by-side `QEMU` & `crosvm` (`gfxstream`/Venus) execution, control-socket `suspend`/`resume`/`stop`, live `QEMU ↔ crosvm` per-instance switching, and shared `cosmodroid.fps_limit` kernel cmdline generation.
- Added atomic per-instance `userdata.qcow2` snapshot manager (`cosmodroid-hypervisor::snapshots`) and safe `/proc/<pid>` RSS/CPU telemetry reader (`cosmodroid-hypervisor::telemetry`).
- Extended `cosmodroid-proto` and `cosmodroid-guest-agent` with `OpenVirtualDisplayApp`, `CloseVirtualDisplay`, `SetFpsLimit` (FPS cap + audio mute), `SimulateBattery`, and `SetAirplaneMode` (backed by both `ShellAndroidSystem` and `MockAndroidSystem`).
- Added `cosmodroid-daemon::multi_instance_ops` handling `UpdateInstanceConfig`, `SetEcoMode`/`SetAllEcoMode`, `BatchGroupAction` (with configurable staggered boot delay), `GetTelemetry` + `ResourceBudgetWarning` events, proportional `Multi-Instance Sync` mirroring touch & key events with package exclusions, disk snapshots, virtual sensors, COSMIC layout calculations, and Single-App `VirtualDisplay` sessions with pinnable `.desktop` launchers.
- Added Phase 7 CLI subcommands: `cosmodroid instance configure|eco|group|snapshot|telemetry|layout`, `instance dry-run --hypervisor crosvm`, `cosmodroid sync status|start|stop`, `cosmodroid sensor presets|gps|battery|airplane`, and `cosmodroid app single-window --pin-shortcut`.
- Built the native `libcosmic` Multi-Instance Manager drawer (`ContextPage::MultiInstanceManager` in `views/multi_instance.rs` + `multi_instance_tasks.rs`) and upgraded the viewport strip & side toolbar with engine/Eco/Sync badges and one-click Eco-Mode controls.

### Added — Phase 6 (Keymapper Engine, 10-Slot Multi-Touch, Wayland FPS Pointer Lock, Gamepad Engine & Visual COSMIC Editor)
- Built deterministic 10-slot `MultiTouchSynthesizer` (`cosmodroid-input::multitouch`) with Linux Multi-Touch Protocol Type B (`ABS_MT_SLOT`, `ABS_MT_TRACKING_ID`, `ABS_MT_POSITION_X/Y`, `BTN_TOUCH`, `SYN_REPORT`) `evdev` frame generation ensuring zero slot collisions across simultaneous WASD, FPS mouse aim, fire, and skill taps.
- Built stateful `KeymapperEngine` (`cosmodroid-input::engine`) with 8-direction normalized `WASD` (`1/sqrt(2)` diagonal clamping), infinite 360-degree FPS camera look with automatic viewport-edge recentering, cursor-aimed `MOBA` skillshots (`MobaSkillShot`), `RepeatTap`, timed `Macro` sequences, and automatic per-package profile switching on Android foreground changes.
- Added Wayland FPS pointer-lock controller (`cosmodroid-input::wayland_pointer`) for `zwp_pointer_constraints_v1` / `zwp_relative_pointer_v1` with safe `F1` toggle, `Escape` emergency release, focus-loss unlock, and COSMIC compositor capability probing.
- Added pure-Rust Linux Gamepad enumerator (`/sys/class/input/js*` detecting Xbox, `DualSense`, and Switch Pro controllers) and dual-mode `GamepadMapper` (`TouchMapped` with radial deadzone + `NativePassthrough`) under `cosmodroid-input::gamepad`.
- Added atomic `KeymapRepository` (`cosmodroid-input::repository`) storing per-package `.ron` profiles under `~/.config/cosmodroid/keymaps/`, built-in `FPS`/`MOBA`/`RPG` presets, and community `.json`/`.ron` import/export.
- Extended `cosmodroid-proto`, `cosmodroid-guest-agent` (`InjectTouchEvents` via Android `input touchscreen motionevent` + `MockAndroidSystem` recording), and `cosmodroid-daemon` (`input_ops.rs` managing keymap CRUD, gamepad discovery, foreground auto-switching, and multi-touch forwarding).
- Added `cosmodroid keymap list|show|preset|export|import|delete` and `cosmodroid gamepad list` CLI subcommands.
- Built the visual COSMIC Keymapper & Gamepad Editor (`ContextPage::KeymapperEditor` + translucent viewport Keymapper HUD overlay + side toolbar FPS Pointer Lock toggle) in `cosmodroid-ui`.

### Added — Phase 5 (AOSP x86_64 `EROFS` Image Pipeline, Offline Bundle Importer & Modular Overlays)
- Added `cosmodroid-image::signing` (`Ed25519` keypair generation with `0600` private key permissions, detached `manifest.json.sig` signing and verification) plus `cosmodroid image keygen`, `build-manifest --sign-key`, `import-offline --public-key`, `verify --public-key`, and `export-offline`.
- Added incremental channel-aware image updates (`fetch_catalog_for_channel`, `check_image_updates` skipping unchanged `system.erofs` partitions), safe image removal (`remove_image`), and orphan pruning (`cosmodroid image updates|remove|prune`) with UI channel switching (`Stable`/`Beta`/`Nightly`) & image management in Settings.
- Added `cosmodroid-image::overlay` (`OverlayManager`) managing modular read-only `EROFS` overlays (`microG`, optional user-installed ARM translators, optional Google Services) with Android API compatibility bounds (`min_api`/`max_api`), per-instance exclusions (`InstanceConfig::disabled_overlays`), `verify_all`, local/HTTP(S) `.erofs`/`.erofs.zst` installation, and atomic `registry.json` persistence.
- Added `cosmodroid-image::builder` (`build_release_bundle`, `import_offline_bundle_verified`, `export_offline_bundle`) producing deterministic `manifest.json`, `catalog.json`, optional `manifest.json.sig`, and `zstd`-compressed release artifacts.
- Created open-source AOSP 15/16 `x86_64` VirtIO build pipeline under `image-builder/` (`BoardConfig.mk` with 16 KB page alignment readiness, `cosmodroid_x86_64.mk` with freeform windowing & embedded `cosmodroid-guest-agent`, `fstab.cosmodroid`, `init.cosmodroid.rc`, real `overlayfs` lowerdir merger & `/proc/cmdline` property boot script `cosmodroid-mount-overlays.sh`, Linux 6.12+ `cosmodroid_virtio_defconfig`, reproducible Docker/Podman `Dockerfile.aosp` + `build-aosp.sh`, `build-microg-overlay.sh`, `package-release.sh`, `.github/workflows/image-build.yml`, and `docs/IMAGE_PIPELINE.md`).
- Extended `cosmodroid-hypervisor` (`OverlayMount` + `build_qemu_args`) to attach compatible read-only `EROFS` overlays as `virtio-blk` drives (`/dev/block/vdd+`), advertise `androidboot.cosmodroid.overlays=...`, and inject sanitized `DeviceProfile` properties (`cosmodroid.brand/model/manufacturer/device/refresh_hz`) onto the kernel command line.
- Wired `CheckImageUpdates`, `RemoveImage`, `PruneImages`, `ImportOfflineImage`, `ExportOfflineImage`, `CloneInstance` (`CoW`), `ResetInstance` (1-second factory reset), `SetInstanceOverlayDisabled`, and overlay RPCs into `cosmodroid-daemon`, CLI (`instance clone|reset|overlay`, `overlay verify --all`), and `cosmodroid-ui` (CoW Clone & Factory Reset buttons, Image Channel picker, Installed Images card, and Modular Overlay Manager).

### Added — Phase 4 (Multi-Source Store Engine, Split-APK/XAPK Unpacker & One-Click Install)
- Added `cosmodroid-core::shortcuts` atomic COSMIC / FreeDesktop `.desktop` launcher generator (`~/.local/share/applications/cosmodroid-app-<pkg>.desktop`) with cached app icon support.
- Built pure-Rust, zero-codegen `Protobuf` wire codec (`cosmodroid-store::protobuf_wire`) decoding Google Play `FDFE` `ResponseWrapper` / `AndroidAppDeliveryData` responses with base APKs, Split-APK ABI slices, and `OBB` expansion files.
- Implemented `GooglePlayProvider` (`cosmodroid-store::google_play`) supporting zero-login storefront metadata/search scraping (`JSON-LD` + meta tags), Aurora-compatible anonymous token dispenser auth, personal OAuth/AAS sessions (`PlayAuthStore` with `0600` permissions), and `DeviceProfile`-spoofed `FDFE` `/purchase` + `/delivery` resolution.
- Implemented `FDroidProvider` (`cosmodroid-store::fdroid`) against F-Droid's open search & v1 package APIs, extensible `CompatibilityDatabase` (`compatibility.json` overrides + notes/GPU hints), and bounded `IconCache` (`MAX_ICON_BYTES = 2 MiB`).
- Added zip-slip-safe `.apk`/`.xapk`/`.apkm`/`.apks` unpacker (`cosmodroid-store::bundle`) ordering base APKs first and extracting `OBB` files, plus `StoreAggregator` (`cosmodroid-store::aggregator`) with concurrent search merging, metadata caching, `check_updates`, and SHA-256 verified download staging.
- Wired live `SearchStore`, `GetStoreDetails`, `CheckAppUpdates`, `InstallApp`, `UninstallApp` (with automatic `.desktop` removal), Play auth RPCs, and `DaemonClient::subscribe_events` streaming into `cosmodroid-daemon`.
- Added `cosmodroid store` (`search`, `details`, `install` with live progress, `updates`, `auth status|anonymous|login|logout`, `unpack`) and `cosmodroid app uninstall` CLI commands.
- Upgraded `libcosmic` Store & Settings UI (`cosmodroid-ui`) with live `DaemonEvent` progress bars, source/compatibility filters, local `.apk`/`.xapk` installer bar, update checker, cached app icons, `ContextPage::AppDetails` drawer with instance picker, and Play Store auth controls.

### Added — Phase 3 (Android Rust Guest Agent, `AF_VSOCK` Bridge & Desktop Integration)
- Built full `cosmodroid-guest-agent` crate & standalone binary (`cosmodroid-guest-agent`) with `AndroidSystem` abstraction (`ShellAndroidSystem` for live `pm install-create/write/commit`, OBB staging, `am`, `wm`, `dumpsys`, `cmd clipboard`, `input keyevent` + `MockAndroidSystem` for local testing).
- Added dual `AF_VSOCK` (`tokio-vsock` port `5500`) and Unix-socket server loops in `cosmodroid-guest-agent`, plus Android boot service template `android/init.cosmodroid.rc`.
- Added `GuestClient` (`AF_VSOCK` + Unix-socket fallback) and `org.freedesktop.Notifications` COSMIC notification bridge to `cosmodroid-daemon`.
- Wired real `ListGuestApps`, `InstallLocalApk`, `LaunchApp`, `StopApp`, `InjectKeyEvent`, and `SetGuestClipboard` RPC forwarding through `Orchestrator`.
- Added `cosmodroid app` CLI subcommands (`list`, `install`, `launch`, `stop`, `key`, `clipboard`) and connected `libcosmic` UI's Back/Home navigation buttons to real `InjectKeyEvent` RPCs.

### Added — Phase 2 (COSMIC Native UI & QEMU D-Bus/DMA-BUF Display Bridge)
- Built full `libcosmic` 1.0 desktop application (`cosmodroid-ui`) with automatic COSMIC live theme sync (dark/light, accent colors, density, frosted glass), `NavBar`, `HeaderBar`, and `ContextDrawer` (`About`, `QuickControls`, `CreateInstance`).
- Added original vector app icon (`crates/cosmodroid-ui/resources/icons/cosmodroid.svg`).
- Implemented modular COSMIC views: `Library` (with First-Launch `EROFS` image download wizard & quick-launch shelf), `Store` (search + compatibility badges ready for Phase 4), `Instances` (BlueStacks-style embedded viewport, side control toolbar, FPS HUD, and multi-instance strip), and `Settings` (persistent `config.ron` toggles + live `cosmodroid-doctor` panel).
- Added QEMU `org.qemu.Display1` peer D-Bus / `DMA-BUF` display bridge (`cosmodroid-ui::display_bridge`) with `DRM FourCC` descriptor parsing, `SetUIInfo` dynamic resize support, bounds-check-free `BGRX -> RGBA` fallback converter, and rolling `FrameStatsTracker`.
- Updated GitHub Actions CI (`ci.yml`) with Linux Wayland/`xkbcommon`/D-Bus/EGL/GBM build libraries.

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
