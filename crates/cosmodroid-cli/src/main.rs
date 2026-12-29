//! `cosmodroid` — Command-line interface, diagnostics, image manager, and VM controller for `CosmoDroid`.

mod app_commands;
mod commands;
mod input_commands;
mod multi_instance_commands;
mod overlay_commands;
mod release_commands;
mod store_commands;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::{Args, Parser, Subcommand};
use cosmodroid_core::{APP_ID, APP_NAME, CosmoDroidPaths, DeviceProfile};
use cosmodroid_doctor::{ReadinessLevel, format_report, run_diagnostics};
use cosmodroid_input::KeymapProfile;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "cosmodroid",
    version = cosmodroid_core::APP_VERSION,
    about = "COSMIC-native, KVM-powered Android emulator for Linux (GPL-3.0)"
)]
pub(crate) struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    #[command(
        about = "Inspect host KVM, GPU/Vulkan, disk, permissions, QEMU/crosvm, and COSMIC readiness"
    )]
    Doctor {
        #[arg(
            long,
            help = "Emit machine-readable JSON instead of human-readable text"
        )]
        json: bool,
        #[arg(long, help = "Exit with code 1 if any blocking [FAIL] check is found")]
        strict: bool,
    },
    #[command(
        about = "Check or install new CosmoDroid releases directly from GitHub Releases (SHA-256 verified)"
    )]
    Update {
        #[command(subcommand)]
        action: UpdateAction,
    },
    #[command(
        about = "Inspect or install Linux user daemon service, desktop launcher, and KVM/udev fix script"
    )]
    Setup {
        #[arg(
            long,
            help = "Install user systemd daemon unit and COSMIC desktop launcher"
        )]
        apply_user: bool,
        #[arg(
            long,
            help = "Print the sudo script to install udev rules and kvm/render groups"
        )]
        print_privileged_fix: bool,
        #[arg(
            long,
            help = "Override CosmoDroid binaries directory when using --apply-user"
        )]
        bin_dir: Option<PathBuf>,
    },
    #[command(about = "Export a privacy-redacted diagnostics ZIP bundle safe for GitHub Issues")]
    SupportBundle {
        #[arg(
            long,
            help = "Output .zip path (default: ./cosmodroid-support-bundle.zip)"
        )]
        out: Option<PathBuf>,
    },
    #[command(about = "Run built-in input latency, 1080p frame-copy, disk & GPU matrix benchmark")]
    Bench {
        #[arg(long, help = "Emit machine-readable JSON instead of Markdown table")]
        json: bool,
        #[arg(long, help = "Emit GitHub-flavored Markdown report (default)")]
        markdown: bool,
    },
    #[command(
        about = "Export or import CosmoDroid config, keymaps, instances & optional snapshots"
    )]
    Backup {
        #[command(subcommand)]
        action: BackupAction,
    },
    #[command(about = "Generate shell auto-completion script (bash, zsh, or fish)")]
    Completions {
        #[arg(help = "Target shell: bash, zsh, or fish")]
        shell: String,
    },
    #[command(
        about = "Print resolved XDG directories used for images, instances, keymaps, and cache"
    )]
    Paths {
        #[arg(long, help = "Create all CosmoDroid XDG directories if missing")]
        init: bool,
    },
    #[command(about = "Inspect or initialize global RON configuration (config.ron)")]
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
    #[command(about = "Query or inspect the background cosmodroid-daemon orchestrator")]
    Daemon {
        #[command(subcommand)]
        action: DaemonAction,
    },
    #[command(about = "Download, package, import, verify, and list read-only Android EROFS images")]
    Image {
        #[command(subcommand)]
        action: ImageAction,
    },
    #[command(
        about = "Manage modular read-only EROFS overlays (open-source microG, optional ARM translators)"
    )]
    Overlay {
        #[command(subcommand)]
        action: OverlayAction,
    },
    #[command(about = "Create, configure, snapshot, group, and control multi-instance Android VMs")]
    Instance {
        #[command(subcommand)]
        action: InstanceAction,
    },
    #[command(about = "Manage Multi-Instance Sync mirroring keyboard & proportional touch inputs")]
    Sync {
        #[command(subcommand)]
        action: SyncAction,
    },
    #[command(about = "Simulate per-instance GPS coordinates, battery level, and airplane mode")]
    Sensor {
        #[command(subcommand)]
        action: SensorAction,
    },
    #[command(about = "Manage and control Android apps inside a running VM via guest-agent")]
    App {
        #[command(subcommand)]
        action: AppAction,
    },
    #[command(
        about = "Search Google Play / F-Droid, one-click install apps, and unpack XAPK/APKM bundles"
    )]
    Store {
        #[command(subcommand)]
        action: StoreAction,
    },
    #[command(about = "Manage per-app RON/JSON keymapper profiles and FPS/MOBA/RPG presets")]
    Keymap {
        #[command(subcommand)]
        action: KeymapAction,
    },
    #[command(about = "Inspect connected Linux gamepads and Wayland FPS pointer-lock readiness")]
    Gamepad {
        #[command(subcommand)]
        action: GamepadAction,
    },
    #[command(
        about = "List built-in Android device profiles used for VM identity & Play Store queries"
    )]
    Profiles,
    #[command(about = "Print a starter RON keymap template for a given Android package name")]
    KeymapTemplate {
        #[arg(help = "Target Android package ID (e.g. com.example.game)")]
        package_name: String,
    },
}

#[derive(Debug, Clone, Copy, Subcommand)]
pub enum ConfigAction {
    #[command(about = "Print the current global configuration in RON format")]
    Show,
    #[command(about = "Write default config.ron if it does not already exist")]
    Init,
}

#[derive(Debug, Clone, Copy, Subcommand)]
pub enum DaemonAction {
    #[command(about = "Check whether cosmodroid-daemon is running and print runtime metrics")]
    Status,
}

#[derive(Debug, Subcommand)]
pub enum ImageAction {
    #[command(about = "List locally installed Android EROFS images")]
    List,
    #[command(about = "Fetch available Android images from the remote or custom catalog")]
    Catalog {
        #[arg(long, help = "Override catalog URL or local JSON path")]
        catalog_url: Option<String>,
        #[arg(long, help = "Filter catalog by channel (stable, beta, nightly)")]
        channel: Option<String>,
    },
    #[command(about = "Check installed images for incremental updates in the active channel")]
    Updates {
        #[arg(long, help = "Override channel (stable, beta, nightly)")]
        channel: Option<String>,
        #[arg(long, help = "Override catalog URL or local JSON path")]
        catalog_url: Option<String>,
    },
    #[command(about = "Download, decompress (.zst), and SHA-256 verify an Android image")]
    Pull {
        #[arg(help = "Image ID from the catalog (omit when using --manifest-file)")]
        image_id: Option<String>,
        #[arg(long, help = "Override catalog URL or local JSON path")]
        catalog_url: Option<String>,
        #[arg(long, help = "Install directly from a local ImageManifest JSON file")]
        manifest_file: Option<PathBuf>,
    },
    #[command(about = "Re-verify SHA-256 checksums and optional Ed25519 signature of an image")]
    Verify {
        #[arg(help = "Installed image ID to verify")]
        image_id: String,
        #[arg(
            long,
            help = "Optional Ed25519 public key hex string or .pub file path"
        )]
        public_key: Option<String>,
    },
    #[command(about = "Remove an installed image if no VM instance references it")]
    Remove {
        #[arg(help = "Installed image ID to remove")]
        image_id: String,
    },
    #[command(about = "Remove all installed Android images not referenced by any VM instance")]
    Prune,
    #[command(about = "Generate a fresh Ed25519 release signing keypair (.key + .pub)")]
    Keygen {
        #[arg(
            long,
            help = "Directory to write cosmodroid-release.key (0600) and .pub"
        )]
        out_dir: PathBuf,
    },
    #[command(
        about = "Import an Offline All-in-One EROFS image bundle directory and verify SHA-256"
    )]
    ImportOffline {
        #[arg(help = "Path to bundle directory containing manifest.json and EROFS/zst files")]
        bundle_dir: PathBuf,
        #[arg(
            long,
            help = "Optional Ed25519 public key hex or .pub file path to verify signature"
        )]
        public_key: Option<String>,
    },
    #[command(about = "Export an installed EROFS image into a portable offline bundle directory")]
    ExportOffline {
        #[arg(help = "Installed image ID to export")]
        image_id: String,
        #[arg(long, help = "Destination directory for the portable offline bundle")]
        out: PathBuf,
        #[arg(long, help = "Compress exported artifacts with zstd (.zst)")]
        compress_zstd: bool,
        #[arg(long, default_value_t = 6, help = "zstd compression level (1..=19)")]
        zstd_level: i32,
    },
    #[command(
        about = "Package built AOSP EROFS boot artifacts into manifest.json, catalog.json & .zst"
    )]
    BuildManifest(Box<BuildManifestArgs>),
}

#[derive(Debug, Args)]
pub struct BuildManifestArgs {
    #[arg(long, help = "Unique image identifier (e.g. aosp-15-x86_64)")]
    pub id: String,
    #[arg(
        long,
        default_value = "CosmoDroid AOSP 15 x86_64 VirtIO",
        help = "Human-readable name"
    )]
    pub name: String,
    #[arg(long, default_value = "15", help = "Android version string")]
    pub android_version: String,
    #[arg(long, default_value_t = 35, help = "Android API level")]
    pub api_level: u32,
    #[arg(long, default_value = "0.5.0", help = "Semantic release version")]
    pub release_version: String,
    #[arg(
        long,
        default_value = "stable",
        help = "Release channel (stable, beta, nightly)"
    )]
    pub channel: String,
    #[arg(long, help = "Path to built guest kernel (vmlinuz)")]
    pub kernel: PathBuf,
    #[arg(long, help = "Path to built initrd image (initrd.img)")]
    pub initrd: PathBuf,
    #[arg(long, help = "Path to read-only system.erofs image")]
    pub system: PathBuf,
    #[arg(long, help = "Path to read-only vendor.erofs image")]
    pub vendor: PathBuf,
    #[arg(
        long,
        default_value = "",
        help = "Base download URL prefix for release artifacts"
    )]
    pub base_url: String,
    #[arg(long, help = "Compress release artifacts with zstd (.zst)")]
    pub compress_zstd: bool,
    #[arg(long, default_value_t = 9, help = "zstd compression level (1..=19)")]
    pub zstd_level: i32,
    #[arg(
        long,
        help = "Optional Ed25519 private key file (.key) to sign manifest.json into manifest.json.sig"
    )]
    pub sign_key: Option<PathBuf>,
    #[arg(
        long,
        help = "Output directory for manifest.json, catalog.json, and packaged files"
    )]
    pub out: PathBuf,
}

#[derive(Debug, Subcommand)]
pub enum OverlayAction {
    #[command(about = "List installed modular read-only EROFS overlays")]
    List,
    #[command(about = "Install a modular read-only EROFS overlay from a local file or HTTP(S) URL")]
    Install {
        #[arg(help = "Unique overlay identifier (e.g. microg-0.3.6)")]
        id: String,
        #[arg(long, help = "Human-readable overlay display name")]
        name: Option<String>,
        #[arg(
            long,
            default_value = "microg",
            help = "Overlay kind (microg, arm_translator, google_services)"
        )]
        kind: String,
        #[arg(long, default_value = "1.0.0", help = "Overlay module version")]
        version: String,
        #[arg(long, default_value = "", help = "Short description")]
        description: String,
        #[arg(long, help = "Local .erofs/.erofs.zst path or HTTP(S) URL")]
        source: String,
        #[arg(long, help = "Optional expected uncompressed SHA-256 hex digest")]
        sha256: Option<String>,
        #[arg(long, help = "Optional minimum compatible Android API level")]
        min_api: Option<u32>,
        #[arg(long, help = "Optional maximum compatible Android API level")]
        max_api: Option<u32>,
    },
    #[command(about = "Enable an installed overlay so VMs mount it read-only on boot")]
    Enable {
        #[arg(help = "Overlay ID to enable")]
        id: String,
    },
    #[command(about = "Disable an installed overlay without deleting it")]
    Disable {
        #[arg(help = "Overlay ID to disable")]
        id: String,
    },
    #[command(about = "Re-verify SHA-256 integrity of one or all installed overlay images")]
    Verify {
        #[arg(help = "Overlay ID to verify (omit when using --all)")]
        id: Option<String>,
        #[arg(long, help = "Verify every installed overlay image")]
        all: bool,
    },
    #[command(about = "Permanently remove an installed overlay from disk")]
    Remove {
        #[arg(help = "Overlay ID to remove")]
        id: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum InstanceAction {
    #[command(about = "List all configured Android VM instances")]
    List,
    #[command(about = "Create and persist a new Android VM instance configuration")]
    Create {
        #[arg(help = "Human-readable name for the VM instance")]
        name: String,
        #[arg(
            long,
            default_value = "bliss-os-16-x86_64",
            help = "Shared read-only base Android image ID"
        )]
        image: String,
        #[arg(
            long,
            default_value = "asus-rog-phone-9",
            help = "Device profile ID (see `cosmodroid profiles`)"
        )]
        profile: String,
        #[arg(long, help = "Override virtual CPU core count")]
        vcpus: Option<u32>,
        #[arg(long, help = "Override RAM allocation in MiB")]
        ram_mib: Option<u32>,
        #[arg(long, help = "Hypervisor backend (qemu or crosvm)")]
        hypervisor: Option<String>,
        #[arg(
            long,
            help = "Optional group tag for batch operations (e.g. Main, Farm)"
        )]
        group: Option<String>,
    },
    #[command(about = "Edit per-instance CPU, RAM, FPS, resolution, GPU, hypervisor, or group")]
    Configure(Box<ConfigureInstanceArgs>),
    #[command(about = "Display full RON configuration of an instance by UUID or exact name")]
    Show {
        #[arg(help = "Instance UUID or exact instance name")]
        target: String,
    },
    #[command(about = "Clone an existing VM instance with instant CoW userdata duplication")]
    Clone {
        #[arg(help = "Source instance UUID or exact name")]
        source: String,
        #[arg(help = "Name for the newly cloned VM instance")]
        new_name: String,
    },
    #[command(about = "Factory-reset an instance by wiping its userdata.qcow2 (keeps base EROFS)")]
    Reset {
        #[arg(help = "Instance UUID or exact instance name")]
        target: String,
    },
    #[command(about = "Enable or disable a specific overlay for a single VM instance")]
    Overlay {
        #[arg(help = "Instance UUID or exact instance name")]
        target: String,
        #[arg(help = "Overlay ID to toggle for this instance")]
        overlay_id: String,
        #[arg(long, help = "Allow this overlay to mount for this instance")]
        enable: bool,
        #[arg(long, help = "Exclude this overlay from mounting for this instance")]
        disable: bool,
    },
    #[command(about = "Configure or toggle Eco-Mode (FPS cap / audio mute / pause policy)")]
    Eco {
        #[arg(help = "Instance UUID or exact instance name")]
        target: String,
        #[arg(long, help = "Enable Eco-Mode")]
        on: bool,
        #[arg(long, help = "Disable Eco-Mode")]
        off: bool,
        #[arg(long, help = "Target Eco-Mode FPS cap (5..=30)")]
        fps: Option<u32>,
        #[arg(long, help = "Eco-Mode policy (throttle or pause)")]
        policy: Option<String>,
        #[arg(long, help = "Mute audio while Eco-Mode is active")]
        mute: bool,
        #[arg(long, help = "Keep audio enabled while Eco-Mode is active")]
        no_mute: bool,
    },
    #[command(about = "Run a batch action across all instances in a group (with staggered boot)")]
    Group {
        #[arg(help = "Group tag name (or `all` for every instance)")]
        group: String,
        #[arg(help = "Batch action: start, stop, pause, resume, eco_on, eco_off")]
        action: String,
        #[arg(
            long,
            help = "Delay in seconds between consecutive starts (default: config)"
        )]
        stagger_secs: Option<u64>,
    },
    #[command(about = "Create, list, restore, or delete named userdata snapshots")]
    Snapshot {
        #[command(subcommand)]
        action: SnapshotAction,
    },
    #[command(about = "Show live per-instance CPU, RAM (RSS), FPS, Eco-Mode & OOM budget guard")]
    Telemetry,
    #[command(about = "Compute COSMIC auto-arrange tiling rectangles for multi-instance windows")]
    Layout {
        #[arg(
            long,
            default_value = "2x2",
            help = "Layout preset (2x2, 3x2, main_and_side, cascade)"
        )]
        preset: String,
        #[arg(long, default_value_t = 1920, help = "Host monitor width in pixels")]
        width: u32,
        #[arg(long, default_value_t = 1080, help = "Host monitor height in pixels")]
        height: u32,
        #[arg(long, help = "Optional group filter")]
        group: Option<String>,
    },
    #[command(about = "Delete a saved instance configuration and its local directory")]
    Delete {
        #[arg(help = "Instance UUID or exact instance name")]
        target: String,
    },
    #[command(about = "Print the exact QEMU or crosvm command line resolved for an instance")]
    DryRun {
        #[arg(help = "Instance UUID or exact instance name")]
        target: String,
        #[arg(
            long,
            help = "Override GPU backend (auto, venus, gfxstream, virgl, swiftshader)"
        )]
        gpu: Option<String>,
        #[arg(long, help = "Override hypervisor backend (qemu or crosvm)")]
        hypervisor: Option<String>,
    },
    #[command(about = "Start an Android VM instance via cosmodroid-daemon")]
    Start {
        #[arg(help = "Instance UUID or exact instance name")]
        target: String,
    },
    #[command(about = "Gracefully stop a running VM instance")]
    Stop {
        #[arg(help = "Instance UUID or exact instance name")]
        target: String,
    },
    #[command(about = "Pause a running VM instance (Eco-Mode)")]
    Pause {
        #[arg(help = "Instance UUID or exact instance name")]
        target: String,
    },
    #[command(about = "Resume a paused VM instance")]
    Resume {
        #[arg(help = "Instance UUID or exact instance name")]
        target: String,
    },
}

#[derive(Debug, Args)]
pub struct ConfigureInstanceArgs {
    #[arg(help = "Instance UUID or exact instance name")]
    pub target: String,
    #[arg(long, help = "Virtual CPU core count")]
    pub vcpus: Option<u32>,
    #[arg(long, help = "RAM allocation in MiB")]
    pub ram_mib: Option<u32>,
    #[arg(long, help = "Foreground FPS limit (5..=240)")]
    pub fps_limit: Option<u32>,
    #[arg(long, help = "Display width in pixels")]
    pub width: Option<u32>,
    #[arg(long, help = "Display height in pixels")]
    pub height: Option<u32>,
    #[arg(long, help = "Display density (DPI)")]
    pub dpi: Option<u32>,
    #[arg(long, help = "Device profile ID (see `cosmodroid profiles`)")]
    pub profile: Option<String>,
    #[arg(
        long,
        help = "GPU backend (auto, venus, gfxstream, virgl, swiftshader)"
    )]
    pub gpu: Option<String>,
    #[arg(long, help = "Hypervisor backend (qemu or crosvm)")]
    pub hypervisor: Option<String>,
    #[arg(long, help = "Group tag (pass `none` to clear)")]
    pub group: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum SnapshotAction {
    #[command(about = "Capture a named userdata snapshot (instance must be stopped)")]
    Create {
        #[arg(help = "Instance UUID or exact instance name")]
        target: String,
        #[arg(help = "Snapshot name (e.g. before-patch)")]
        name: String,
        #[arg(
            long,
            default_value = "",
            help = "Optional note describing the snapshot"
        )]
        description: String,
    },
    #[command(about = "List all saved snapshots for an instance")]
    List {
        #[arg(help = "Instance UUID or exact instance name")]
        target: String,
    },
    #[command(about = "Restore a saved snapshot back onto the instance's userdata disk")]
    Restore {
        #[arg(help = "Instance UUID or exact instance name")]
        target: String,
        #[arg(help = "Snapshot name to restore")]
        name: String,
    },
    #[command(about = "Permanently delete a saved snapshot")]
    Delete {
        #[arg(help = "Instance UUID or exact instance name")]
        target: String,
        #[arg(help = "Snapshot name to delete")]
        name: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum SyncAction {
    #[command(about = "Show active Multi-Instance Sync leader, followers, and jitter status")]
    Status,
    #[command(
        about = "Start mirroring keyboard & proportionally scaled touch input from leader to followers"
    )]
    Start {
        #[arg(help = "Leader instance UUID or exact name")]
        leader: String,
        #[arg(required = true, help = "One or more follower instance UUIDs or names")]
        followers: Vec<String>,
        #[arg(
            long,
            default_value_t = 0,
            help = "Max randomized human-like jitter delay in ms (0..=250)"
        )]
        jitter_ms: u32,
        #[arg(long, help = "Disable keyboard mirroring")]
        no_keyboard: bool,
        #[arg(long, help = "Disable touch mirroring")]
        no_touch: bool,
        #[arg(
            long,
            help = "Android package IDs excluded from mirroring (repeatable)"
        )]
        exclude_pkg: Vec<String>,
    },
    #[command(about = "Stop the active Multi-Instance Sync session")]
    Stop,
}

#[derive(Debug, Subcommand)]
pub enum SensorAction {
    #[command(about = "List built-in city GPS presets")]
    Presets,
    #[command(about = "Spoof per-instance GPS coordinates via city preset or explicit lat/lon")]
    Gps {
        #[arg(help = "Instance UUID or exact instance name")]
        target: String,
        #[arg(
            long,
            help = "City preset slug (istanbul, tokyo, new_york, london, san_francisco)"
        )]
        preset: Option<String>,
        #[arg(long, allow_hyphen_values = true, help = "WGS-84 latitude (-90..=90)")]
        lat: Option<f64>,
        #[arg(
            long,
            allow_hyphen_values = true,
            help = "WGS-84 longitude (-180..=180)"
        )]
        lon: Option<f64>,
        #[arg(
            long,
            default_value_t = 20.0,
            allow_hyphen_values = true,
            help = "Altitude in meters"
        )]
        alt: f64,
    },
    #[command(about = "Simulate Android battery percentage and charger state")]
    Battery {
        #[arg(help = "Instance UUID or exact instance name")]
        target: String,
        #[arg(long, help = "Battery percentage (0..=100)")]
        level: u8,
        #[arg(long, help = "Simulate plugged-in AC charger")]
        charging: bool,
        #[arg(long, help = "Simulate discharging battery")]
        discharging: bool,
    },
    #[command(about = "Toggle Android airplane / offline network mode")]
    Airplane {
        #[arg(help = "Instance UUID or exact instance name")]
        target: String,
        #[arg(long, help = "Enable airplane mode")]
        on: bool,
        #[arg(long, help = "Disable airplane mode")]
        off: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum AppAction {
    #[command(about = "List installed Android apps inside an instance")]
    List {
        #[arg(help = "Instance UUID or exact instance name")]
        instance: String,
        #[arg(long, help = "Include system packages in addition to user apps")]
        include_system: bool,
    },
    #[command(about = "Install local APK, Split-APK, or OBB files via Android PackageInstaller")]
    Install {
        #[arg(help = "Instance UUID or exact instance name")]
        instance: String,
        #[arg(help = "Target Android package ID (e.g. com.example.game)")]
        package_name: String,
        #[arg(
            required = true,
            help = "One or more APK/Split-APK/OBB paths accessible to guest"
        )]
        files: Vec<String>,
        #[arg(long, default_value_t = true, help = "Auto-grant runtime permissions")]
        grant_permissions: bool,
    },
    #[command(about = "Launch an installed Android app inside an instance")]
    Launch {
        #[arg(help = "Instance UUID or exact instance name")]
        instance: String,
        #[arg(help = "Android package ID")]
        package_name: String,
        #[arg(
            long,
            help = "Request a dedicated VirtualDisplay for single-app window mode"
        )]
        single_window: bool,
    },
    #[command(
        about = "Open an Android app in its own dedicated VirtualDisplay window & optional COSMIC Dock launcher"
    )]
    SingleWindow {
        #[arg(help = "Instance UUID or exact instance name")]
        instance: String,
        #[arg(help = "Android package ID")]
        package_name: String,
        #[arg(long, help = "VirtualDisplay width in pixels")]
        width: Option<u32>,
        #[arg(long, help = "VirtualDisplay height in pixels")]
        height: Option<u32>,
        #[arg(long, help = "VirtualDisplay density (DPI)")]
        dpi: Option<u32>,
        #[arg(
            long,
            help = "Generate a pinnable COSMIC .desktop single-window launcher"
        )]
        pin_shortcut: bool,
    },
    #[command(about = "Force-stop a running Android app inside an instance")]
    Stop {
        #[arg(help = "Instance UUID or exact instance name")]
        instance: String,
        #[arg(help = "Android package ID")]
        package_name: String,
    },
    #[command(about = "Uninstall an Android app and remove its COSMIC .desktop shortcut")]
    Uninstall {
        #[arg(help = "Instance UUID or exact instance name")]
        instance: String,
        #[arg(help = "Android package ID")]
        package_name: String,
    },
    #[command(
        about = "Inject an Android navigation or volume keyevent (back, home, recents, vol-up, vol-down)"
    )]
    Key {
        #[arg(help = "Instance UUID or exact instance name")]
        instance: String,
        #[arg(help = "Key name (back, home, recents, vol-up, vol-down) or numeric keycode")]
        key: String,
    },
    #[command(about = "Sync text into the Android guest clipboard")]
    Clipboard {
        #[arg(help = "Instance UUID or exact instance name")]
        instance: String,
        #[arg(help = "Clipboard text to write into Android")]
        text: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum StoreAction {
    #[command(about = "Search Android apps and games across Google Play and F-Droid")]
    Search {
        #[arg(help = "Search query or Android package ID")]
        query: String,
        #[arg(
            long,
            default_value_t = 15,
            help = "Maximum number of results to print"
        )]
        limit: usize,
        #[arg(
            long,
            help = "Query upstream stores directly without routing through cosmodroid-daemon"
        )]
        direct: bool,
    },
    #[command(about = "Show rich metadata, compatibility note, and ABIs for a package")]
    Details {
        #[arg(help = "Android package ID (e.g. org.videolan.vlc)")]
        package_name: String,
        #[arg(
            long,
            default_value = "auto",
            help = "Preferred store source (auto, google_play, f_droid)"
        )]
        source: String,
    },
    #[command(
        about = "Download, verify, and one-click install an app into an Android instance via daemon"
    )]
    Install {
        #[arg(help = "Instance UUID or exact instance name")]
        instance: String,
        #[arg(help = "Android package ID (e.g. org.videolan.vlc)")]
        package_name: String,
        #[arg(
            long,
            default_value = "auto",
            help = "Preferred store source (auto, google_play, f_droid)"
        )]
        source: String,
    },
    #[command(about = "Check installed user apps in an instance for upstream store updates")]
    Updates {
        #[arg(help = "Instance UUID or exact instance name")]
        instance: String,
    },
    #[command(about = "Manage Google Play anonymous dispenser or personal FDFE sessions")]
    Auth {
        #[command(subcommand)]
        action: StoreAuthAction,
    },
    #[command(about = "Unpack a local .xapk, .apkm, or .apks Split-APK/OBB bundle")]
    Unpack {
        #[arg(help = "Path to local .xapk, .apkm, or .apks archive")]
        bundle: PathBuf,
        #[arg(long, help = "Output directory for extracted APK splits and OBB files")]
        out: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
pub enum StoreAuthAction {
    #[command(about = "Show current Google Play session and token dispenser status")]
    Status,
    #[command(
        about = "Acquire an anonymous Play session from an Aurora-compatible token dispenser"
    )]
    Anonymous {
        #[arg(
            long,
            help = "Token dispenser endpoint URL (saved in config.ron if provided)"
        )]
        dispenser_url: Option<String>,
    },
    #[command(about = "Save a personal Google Play FDFE session (stored with 0600 permissions)")]
    Login {
        #[arg(long, help = "Google account email")]
        email: String,
        #[arg(long, help = "FDFE OAuth/AAS authentication token")]
        token: String,
        #[arg(long, help = "Google Services Framework (GSF) device ID")]
        gsf_id: String,
    },
    #[command(about = "Sign out and delete the stored Google Play session file")]
    Logout,
}

#[derive(Debug, Subcommand)]
pub enum KeymapAction {
    #[command(about = "List all saved per-package keymapper profiles")]
    List,
    #[command(about = "Print a saved keymap profile as RON (or --json)")]
    Show {
        #[arg(help = "Target Android package ID")]
        package_name: String,
        #[arg(long, help = "Print as community JSON instead of RON")]
        json: bool,
    },
    #[command(about = "Generate and save an FPS, MOBA, or RPG starter preset for a package")]
    Preset {
        #[arg(help = "Target Android package ID")]
        package_name: String,
        #[arg(
            long,
            default_value = "fps",
            help = "Preset archetype (fps, moba, or rpg)"
        )]
        kind: String,
    },
    #[command(about = "Export a saved keymap profile to a .ron or community .json file")]
    Export {
        #[arg(help = "Target Android package ID")]
        package_name: String,
        #[arg(long, help = "Destination file path")]
        out: PathBuf,
        #[arg(long, default_value = "ron", help = "Export format (ron or json)")]
        format: String,
    },
    #[command(about = "Import a community .ron or .json keymap profile into CosmoDroid")]
    Import {
        #[arg(help = "Path to .ron or .json keymap profile file")]
        file: PathBuf,
    },
    #[command(about = "Delete a saved keymap profile")]
    Delete {
        #[arg(help = "Target Android package ID")]
        package_name: String,
    },
}

#[derive(Debug, Clone, Copy, Subcommand)]
pub enum GamepadAction {
    #[command(about = "List connected Linux gamepads and Wayland FPS pointer-lock status")]
    List,
}

#[derive(Debug, Subcommand)]
pub enum UpdateAction {
    #[command(about = "Check GitHub Releases for a newer CosmoDroid version")]
    Check {
        #[arg(long = "repo", help = "Override GitHub repository slug (owner/repo)")]
        repo_slug: Option<String>,
        #[arg(
            long,
            help = "Override GitHub REST API base URL (for mirrors or tests)"
        )]
        api_base: Option<String>,
        #[arg(long, help = "Include pre-release tags (-beta, -rc)")]
        prerelease: bool,
    },
    #[command(about = "Download, SHA-256 verify, and atomically install the latest GitHub Release")]
    Apply {
        #[arg(long = "repo", help = "Override GitHub repository slug (owner/repo)")]
        repo_slug: Option<String>,
        #[arg(long, help = "Override GitHub REST API base URL")]
        api_base: Option<String>,
        #[arg(
            long,
            help = "Target binary installation directory (default: current exe dir or ~/.local/bin)"
        )]
        bin_dir: Option<PathBuf>,
        #[arg(
            long,
            help = "Optional Ed25519 release public key hex for verifying SHA256SUMS.sig"
        )]
        public_key: Option<String>,
        #[arg(long, help = "Include pre-release tags (-beta, -rc)")]
        prerelease: bool,
        #[arg(long, help = "Reinstall even if already on the latest version")]
        force: bool,
    },
    #[command(about = "Persist the GitHub owner/repo slug used for self-updates in config.ron")]
    SetRepo {
        #[arg(help = "GitHub repository slug (e.g. myuser/cosmodroid)")]
        repo_slug: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum BackupAction {
    #[command(
        about = "Export config, keymaps, instances, and optional snapshots into a ZIP archive"
    )]
    Export {
        #[arg(
            long,
            default_value = "cosmodroid-backup.zip",
            help = "Destination .zip path"
        )]
        out: PathBuf,
        #[arg(long, help = "Include per-instance userdata snapshots in the backup")]
        include_snapshots: bool,
    },
    #[command(about = "Restore a previously exported CosmoDroid backup archive")]
    Import {
        #[arg(help = "Path to backup .zip archive")]
        archive: PathBuf,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")),
        )
        .init();

    match run(Cli::parse()).await {
        Ok(code) => code,
        Err(err) => {
            eprintln!("error: {err:#}");
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> Result<ExitCode> {
    match cli.command {
        Commands::Doctor { json, strict } => {
            let report = run_diagnostics();
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                print!("{}", format_report(&report));
            }
            if strict && report.readiness == ReadinessLevel::Blocked {
                return Ok(ExitCode::FAILURE);
            }
        }
        Commands::Update { action } => release_commands::handle_update(action).await?,
        Commands::Setup {
            apply_user,
            print_privileged_fix,
            bin_dir,
        } => release_commands::handle_setup(apply_user, print_privileged_fix, bin_dir)?,
        Commands::SupportBundle { out } => release_commands::handle_support_bundle(out)?,
        Commands::Bench { json, markdown: _ } => release_commands::handle_bench(json)?,
        Commands::Backup { action } => release_commands::handle_backup(action)?,
        Commands::Completions { shell } => release_commands::handle_completions(&shell)?,
        Commands::Paths { init } => {
            let paths = CosmoDroidPaths::resolve()?;
            if init {
                paths.ensure_all()?;
            }
            println!("{APP_NAME} ({APP_ID}) XDG Paths:");
            println!("  config    : {}", paths.config_dir.display());
            println!("  data      : {}", paths.data_dir.display());
            println!("  images    : {}", paths.images_dir().display());
            println!("  overlays  : {}", paths.overlays_dir().display());
            println!("  instances : {}", paths.instances_dir().display());
            println!("  keymaps   : {}", paths.keymaps_dir().display());
            println!("  cache     : {}", paths.cache_dir.display());
            println!("  runtime   : {}", paths.runtime_dir.display());
        }
        Commands::Config { action } => commands::handle_config(action)?,
        Commands::Daemon { action } => commands::handle_daemon(action).await?,
        Commands::Image { action } => commands::handle_image(action).await?,
        Commands::Overlay { action } => overlay_commands::handle_overlay(action).await?,
        Commands::Instance { action } => commands::handle_instance(action).await?,
        Commands::Sync { action } => multi_instance_commands::handle_sync(action).await?,
        Commands::Sensor { action } => multi_instance_commands::handle_sensor(action).await?,
        Commands::App { action } => app_commands::handle_app(action).await?,
        Commands::Store { action } => store_commands::handle_store(action).await?,
        Commands::Keymap { action } => input_commands::handle_keymap(action)?,
        Commands::Gamepad { action } => input_commands::handle_gamepad(action),
        Commands::Profiles => {
            for profile in DeviceProfile::built_in_presets() {
                println!(
                    "{:<24} | {} ({} {}) | {}x{} @ {}Hz | API {}",
                    profile.id,
                    profile.display_name,
                    profile.manufacturer,
                    profile.model,
                    profile.default_display.width,
                    profile.default_display.height,
                    profile.default_display.refresh_rate_hz,
                    profile.sdk_version
                );
            }
        }
        Commands::KeymapTemplate { package_name } => {
            let profile = KeymapProfile::fps_template(package_name);
            println!("{}", profile.to_ron_pretty()?);
        }
    }

    Ok(ExitCode::SUCCESS)
}
