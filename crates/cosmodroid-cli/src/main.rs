//! `cosmodroid` — Command-line interface and diagnostics runner for `CosmoDroid`.

use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use cosmodroid_core::{
    APP_ID, APP_NAME, ConfigRepository, CosmoDroidPaths, DeviceProfile, InstanceConfig,
};
use cosmodroid_doctor::{ReadinessLevel, format_report, run_diagnostics};
use cosmodroid_input::KeymapProfile;
use tracing_subscriber::EnvFilter;
use uuid::Uuid;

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
    #[command(about = "Manage saved multi-instance Android VM configurations")]
    Instance {
        #[command(subcommand)]
        action: InstanceAction,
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
enum ConfigAction {
    #[command(about = "Print the current global configuration in RON format")]
    Show,
    #[command(about = "Write default config.ron if it does not already exist")]
    Init,
}

#[derive(Debug, Subcommand)]
enum InstanceAction {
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
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")),
        )
        .init();

    match run(Cli::parse()) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("error: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode> {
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
        Commands::Config { action } => handle_config(action)?,
        Commands::Instance { action } => handle_instance(action)?,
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

fn handle_config(action: ConfigAction) -> Result<()> {
    let repo = ConfigRepository::new(CosmoDroidPaths::resolve()?);
    match action {
        ConfigAction::Show => {
            let config = repo.load_global_config()?;
            let pretty = ron::ser::PrettyConfig::new().struct_names(true);
            println!("{}", ron::ser::to_string_pretty(&config, pretty)?);
        }
        ConfigAction::Init => {
            let path = repo.global_config_path();
            if path.exists() {
                println!("Config already exists at {}", path.display());
            } else {
                let config = repo.load_global_config()?;
                repo.save_global_config(&config)?;
                println!("Initialized default config at {}", path.display());
            }
        }
    }
    Ok(())
}

fn handle_instance(action: InstanceAction) -> Result<()> {
    let repo = ConfigRepository::new(CosmoDroidPaths::resolve()?);
    match action {
        InstanceAction::List => {
            let instances = repo.list_instances()?;
            if instances.is_empty() {
                println!(
                    "No instances configured yet. Create one with `cosmodroid instance create \"Main Gaming\"`."
                );
                return Ok(());
            }
            for inst in instances {
                println!(
                    "{} | {:<20} | {} | {}x{} | {} vCPU / {} MiB | cid={}",
                    inst.id,
                    inst.name,
                    inst.image_id,
                    inst.display.width,
                    inst.display.height,
                    inst.resources.vcpus,
                    inst.resources.memory_mib,
                    inst.vsock_cid
                );
            }
        }
        InstanceAction::Create {
            name,
            image,
            profile,
            vcpus,
            ram_mib,
        } => {
            let chosen_profile = DeviceProfile::built_in_presets()
                .into_iter()
                .find(|p| p.id == profile)
                .with_context(|| {
                    format!("unknown device profile '{profile}' (run `cosmodroid profiles`)")
                })?;

            let cid = repo.allocate_next_vsock_cid()?;
            let mut instance = InstanceConfig::new_default(name, image, cid);
            instance.display = chosen_profile.default_display;
            instance.device_profile = chosen_profile;
            if let Some(cores) = vcpus {
                instance.resources.vcpus = cores;
            }
            if let Some(mem) = ram_mib {
                instance.resources.memory_mib = mem;
            }

            repo.save_instance(&instance)?;
            println!(
                "Created instance '{}' (id: {}, vsock_cid: {}, profile: {})",
                instance.name, instance.id, instance.vsock_cid, instance.device_profile.id
            );
        }
        InstanceAction::Show { target } => {
            let instance = resolve_instance(&repo, &target)?;
            let pretty = ron::ser::PrettyConfig::new().struct_names(true);
            println!("{}", ron::ser::to_string_pretty(&instance, pretty)?);
        }
        InstanceAction::Delete { target } => {
            let instance = resolve_instance(&repo, &target)?;
            repo.delete_instance(instance.id)?;
            println!("Deleted instance '{}' ({})", instance.name, instance.id);
        }
    }
    Ok(())
}

fn resolve_instance(repo: &ConfigRepository, target: &str) -> Result<InstanceConfig> {
    if let Ok(uuid) = Uuid::parse_str(target) {
        return Ok(repo.get_instance(uuid)?);
    }

    let matches: Vec<InstanceConfig> = repo
        .list_instances()?
        .into_iter()
        .filter(|i| i.name == target)
        .collect();

    match matches.as_slice() {
        [single] => Ok(single.clone()),
        [] => bail!("no instance found matching '{target}'"),
        _ => bail!("multiple instances named '{target}'; please specify the UUID instead"),
    }
}
