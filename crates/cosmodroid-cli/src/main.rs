//! `cosmodroid` — Command-line interface, diagnostics, image manager, and VM controller for `CosmoDroid`.

mod app_commands;
mod commands;
mod store_commands;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::{Parser, Subcommand};
use cosmodroid_core::{APP_ID, APP_NAME, CosmoDroidPaths, DeviceProfile};
use cosmodroid_doctor::{ReadinessLevel, format_report, run_diagnostics};
use cosmodroid_input::KeymapProfile;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "cosmodroid",
    version,
    about = "COSMIC-native, KVM-powered Android emulator for Linux (GPL-3.0)"
)]
struct Cli {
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
    #[command(about = "Download, verify, and list read-only Android EROFS base images")]
    Image {
        #[command(subcommand)]
        action: ImageAction,
    },
    #[command(about = "Create, inspect, and control multi-instance Android VMs")]
    Instance {
        #[command(subcommand)]
        action: InstanceAction,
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
    #[command(about = "Re-verify SHA-256 checksums of an installed Android image")]
    Verify {
        #[arg(help = "Installed image ID to verify")]
        image_id: String,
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
            default_value = "aosp-15-x86_64",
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
    },
    #[command(about = "Display full RON configuration of an instance by UUID or exact name")]
    Show {
        #[arg(help = "Instance UUID or exact instance name")]
        target: String,
    },
    #[command(about = "Delete a saved instance configuration and its local directory")]
    Delete {
        #[arg(help = "Instance UUID or exact instance name")]
        target: String,
    },
    #[command(about = "Print the exact QEMU/KVM command line resolved for an instance")]
    DryRun {
        #[arg(help = "Instance UUID or exact instance name")]
        target: String,
        #[arg(
            long,
            help = "Override GPU backend (auto, venus, gfxstream, virgl, swiftshader)"
        )]
        gpu: Option<String>,
    },
    #[command(about = "Start an Android VM instance via cosmodroid-daemon")]
    Start {
        #[arg(help = "Instance UUID or exact instance name")]
        target: String,
    },
    #[command(about = "Gracefully stop a running VM instance via QMP")]
    Stop {
        #[arg(help = "Instance UUID or exact instance name")]
        target: String,
    },
    #[command(about = "Pause a running VM instance (Eco-Mode) via QMP")]
    Pause {
        #[arg(help = "Instance UUID or exact instance name")]
        target: String,
    },
    #[command(about = "Resume a paused VM instance via QMP")]
    Resume {
        #[arg(help = "Instance UUID or exact instance name")]
        target: String,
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
        Commands::Instance { action } => commands::handle_instance(action).await?,
        Commands::App { action } => app_commands::handle_app(action).await?,
        Commands::Store { action } => store_commands::handle_store(action).await?,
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
