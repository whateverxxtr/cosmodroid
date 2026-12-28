//! Command implementations for `config`, `instance`, `image`, and `daemon` subcommands.

use std::path::Path;

use anyhow::{Context, Result, bail};
use cosmodroid_core::{
    AndroidAbi, ConfigRepository, CosmoDroidPaths, DeviceProfile, GpuBackend, ImageChannel,
    ImageManifest, InstanceConfig,
};
use cosmodroid_daemon::DaemonClient;
use cosmodroid_doctor::run_diagnostics;
use cosmodroid_hypervisor::{LaunchArtifacts, OverlayMount, build_qemu_args, resolve_gpu_backend};
use cosmodroid_image::{
    DownloadProgress, ErofsReleaseInput, HttpImageManager, ImageManager, OverlayManager,
    build_release_bundle, import_offline_bundle, verify_installed_image,
};
use cosmodroid_proto::{DaemonRequest, DaemonResponse};
use semver::Version;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::{ConfigAction, DaemonAction, ImageAction, InstanceAction};

pub fn handle_config(action: ConfigAction) -> Result<()> {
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

pub async fn handle_daemon(action: DaemonAction) -> Result<()> {
    let paths = CosmoDroidPaths::resolve()?;
    match action {
        DaemonAction::Status => {
            let mut client = DaemonClient::connect(&paths.daemon_socket(), "cosmodroid-cli")
                .await
                .context("is `cosmodroid-daemon` running?")?;
            match client.call(DaemonRequest::GetDaemonStatus).await? {
                DaemonResponse::DaemonStatus {
                    uptime_secs,
                    running_instances,
                    installed_images,
                } => {
                    println!("cosmodroid-daemon : RUNNING");
                    println!("  socket          : {}", paths.daemon_socket().display());
                    println!("  uptime          : {uptime_secs}s");
                    println!("  running VMs     : {running_instances}");
                    println!("  installed imgs  : {installed_images}");
                }
                DaemonResponse::Error { code, message } => {
                    bail!("daemon error ({code}): {message}")
                }
                other => bail!("unexpected daemon reply: {other:?}"),
            }
        }
    }
    Ok(())
}

pub async fn handle_image(action: ImageAction) -> Result<()> {
    let paths = CosmoDroidPaths::resolve()?;
    match action {
        ImageAction::List => list_images(paths)?,
        ImageAction::Catalog { catalog_url } => {
            let mgr = make_image_manager(paths, catalog_url)?;
            let items = mgr.fetch_catalog().await?;
            for m in items {
                println!(
                    "{:<24} | Android {} (API {}) | {:?} | ~{} MiB download",
                    m.id,
                    m.android_version,
                    m.android_api_level,
                    m.channel,
                    m.total_download_bytes() / (1024 * 1024)
                );
            }
        }
        ImageAction::Pull {
            image_id,
            catalog_url,
            manifest_file,
        } => {
            pull_image(
                paths,
                image_id.as_deref(),
                catalog_url,
                manifest_file.as_deref(),
            )
            .await?;
        }
        ImageAction::Verify { image_id } => {
            let mgr = HttpImageManager::new(paths.clone())?;
            let manifest = mgr.load_installed_manifest(&image_id)?;
            verify_installed_image(&paths, &manifest).await?;
            println!(
                "OK: all {} artifacts for '{}' passed SHA-256 verification.",
                manifest.artifacts.len(),
                manifest.id
            );
        }
        ImageAction::ImportOffline { bundle_dir } => {
            paths.ensure_all()?;
            let manifest = import_offline_bundle(&paths, &bundle_dir).await?;
            println!(
                "Imported offline EROFS image '{}' (Android {}, v{}) into {}.",
                manifest.id,
                manifest.android_version,
                manifest.release_version,
                paths.image_dir(&manifest.id).display()
            );
        }
        ImageAction::BuildManifest(args) => build_image_manifest(*args).await?,
    }
    Ok(())
}

fn list_images(paths: CosmoDroidPaths) -> Result<()> {
    let mgr = HttpImageManager::new(paths)?;
    let installed = mgr.list_installed_manifests()?;
    if installed.is_empty() {
        println!(
            "No Android images installed yet. Run `cosmodroid image catalog`, `cosmodroid image pull <image_id>`, or `cosmodroid image import-offline <dir>`."
        );
        return Ok(());
    }
    for m in installed {
        println!(
            "{:<24} | Android {} (API {}) | v{} | {:?} | {} MiB on disk",
            m.id,
            m.android_version,
            m.android_api_level,
            m.release_version,
            m.channel,
            m.total_disk_bytes() / (1024 * 1024)
        );
    }
    Ok(())
}

async fn build_image_manifest(args: crate::BuildManifestArgs) -> Result<()> {
    let release_version = Version::parse(&args.release_version)
        .with_context(|| format!("invalid semver '{}'", args.release_version))?;
    let channel = match args.channel.to_ascii_lowercase().as_str() {
        "stable" => ImageChannel::Stable,
        "beta" => ImageChannel::Beta,
        "nightly" => ImageChannel::Nightly,
        other => bail!("unknown channel '{other}' (expected stable, beta, or nightly)"),
    };

    let manifest = build_release_bundle(
        &ErofsReleaseInput {
            id: args.id,
            name: args.name,
            android_api_level: args.api_level,
            android_version: args.android_version,
            release_version,
            channel,
            primary_abi: AndroidAbi::X86_64,
            supports_16k_pages: true,
            kernel_path: args.kernel,
            initrd_path: args.initrd,
            system_erofs_path: args.system,
            vendor_erofs_path: args.vendor,
            download_base_url: args.base_url,
            compress_zstd: args.compress_zstd,
            zstd_level: args.zstd_level,
        },
        &args.out,
    )
    .await?;

    println!(
        "Built EROFS release manifest for '{}' ({} artifacts, {} bytes compressed) at {}",
        manifest.id,
        manifest.artifacts.len(),
        manifest.total_download_bytes(),
        args.out.display()
    );
    Ok(())
}

async fn pull_image(
    paths: CosmoDroidPaths,
    image_id: Option<&str>,
    catalog_url: Option<String>,
    manifest_file: Option<&Path>,
) -> Result<()> {
    let mgr = make_image_manager(paths, catalog_url)?;
    let manifest = if let Some(file_path) = manifest_file {
        let raw = tokio::fs::read_to_string(file_path)
            .await
            .with_context(|| format!("failed reading manifest {}", file_path.display()))?;
        serde_json::from_str::<ImageManifest>(&raw)?
    } else {
        let id = image_id.context("provide <IMAGE_ID> or --manifest-file <PATH>")?;
        mgr.fetch_catalog()
            .await?
            .into_iter()
            .find(|m| m.id == id)
            .with_context(|| format!("image '{id}' not found in catalog"))?
    };

    let (tx, mut rx) = mpsc::unbounded_channel::<DownloadProgress>();
    let printer = tokio::spawn(async move {
        let mut last_pct: Option<(String, u64)> = None;
        while let Some(prog) = rx.recv().await {
            let pct = (prog.downloaded_bytes.saturating_mul(100))
                .checked_div(prog.total_bytes)
                .unwrap_or(100);
            let should_print = last_pct.as_ref().is_none_or(|(f, prev)| {
                f != &prog.artifact_filename || pct >= prev + 10 || pct == 100
            });
            if should_print {
                println!(
                    "  [{}] {pct}% ({} / {} bytes)",
                    prog.artifact_filename, prog.downloaded_bytes, prog.total_bytes
                );
                last_pct = Some((prog.artifact_filename, pct));
            }
        }
    });

    println!(
        "Pulling Android image '{}' ({})...",
        manifest.name, manifest.id
    );
    let dir = mgr.install_image_with_progress(&manifest, Some(tx)).await?;
    let _ = printer.await;
    println!("Verified and installed image at {}", dir.display());
    Ok(())
}

pub async fn handle_instance(action: InstanceAction) -> Result<()> {
    let paths = CosmoDroidPaths::resolve()?;
    let repo = ConfigRepository::new(paths.clone());

    match action {
        InstanceAction::List => list_instances(&repo)?,
        InstanceAction::Create {
            name,
            image,
            profile,
            vcpus,
            ram_mib,
        } => create_instance(&repo, name, image, &profile, vcpus, ram_mib)?,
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
        InstanceAction::DryRun { target, gpu } => {
            let instance = resolve_instance(&repo, &target)?;
            print_dry_run(&paths, &instance, gpu.as_deref())?;
        }
        InstanceAction::Start { target } => start_instance(&paths, &repo, &target).await?,
        InstanceAction::Stop { target } => {
            send_simple_instance_rpc(&paths, &repo, &target, "stop", |id| {
                DaemonRequest::StopInstance { instance_id: id }
            })
            .await?;
        }
        InstanceAction::Pause { target } => {
            send_simple_instance_rpc(&paths, &repo, &target, "pause", |id| {
                DaemonRequest::PauseInstance { instance_id: id }
            })
            .await?;
        }
        InstanceAction::Resume { target } => {
            send_simple_instance_rpc(&paths, &repo, &target, "resume", |id| {
                DaemonRequest::ResumeInstance { instance_id: id }
            })
            .await?;
        }
    }
    Ok(())
}

fn list_instances(repo: &ConfigRepository) -> Result<()> {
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
    Ok(())
}

fn create_instance(
    repo: &ConfigRepository,
    name: String,
    image: String,
    profile: &str,
    vcpus: Option<u32>,
    ram_mib: Option<u32>,
) -> Result<()> {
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
    Ok(())
}

async fn start_instance(
    paths: &CosmoDroidPaths,
    repo: &ConfigRepository,
    target: &str,
) -> Result<()> {
    let instance = resolve_instance(repo, target)?;
    let mut client = DaemonClient::connect(&paths.daemon_socket(), "cosmodroid-cli")
        .await
        .context("start `cosmodroid-daemon` first before starting VM instances")?;
    match client
        .call(DaemonRequest::StartInstance {
            instance_id: instance.id.to_string(),
        })
        .await?
    {
        DaemonResponse::InstanceDisplayReady {
            instance_id,
            display_socket,
        } => {
            println!("Started instance '{}' ({instance_id})", instance.name);
            println!("  display socket : {display_socket}");
            Ok(())
        }
        DaemonResponse::Error { code, message } => bail!("start failed ({code}): {message}"),
        other => bail!("unexpected daemon reply: {other:?}"),
    }
}

async fn send_simple_instance_rpc(
    paths: &CosmoDroidPaths,
    repo: &ConfigRepository,
    target: &str,
    verb: &str,
    make_req: impl FnOnce(String) -> DaemonRequest,
) -> Result<()> {
    let instance = resolve_instance(repo, target)?;
    let mut client = DaemonClient::connect(&paths.daemon_socket(), "cosmodroid-cli")
        .await
        .context("is `cosmodroid-daemon` running?")?;
    match client.call(make_req(instance.id.to_string())).await? {
        DaemonResponse::Ok => {
            println!(
                "Action '{verb}' succeeded for '{}' ({})",
                instance.name, instance.id
            );
            Ok(())
        }
        DaemonResponse::Error { code, message } => bail!("{verb} failed ({code}): {message}"),
        other => bail!("unexpected daemon reply: {other:?}"),
    }
}

fn print_dry_run(
    paths: &CosmoDroidPaths,
    instance: &InstanceConfig,
    gpu_override: Option<&str>,
) -> Result<()> {
    let report = run_diagnostics();
    let requested_gpu = match gpu_override {
        Some("venus") => GpuBackend::Venus,
        Some("gfxstream") => GpuBackend::Gfxstream,
        Some("virgl") => GpuBackend::Virgl,
        Some("swiftshader") => GpuBackend::SwiftShader,
        Some("auto") | None => instance.gpu_backend,
        Some(other) => {
            bail!(
                "unknown GPU backend '{other}' (expected: auto, venus, gfxstream, virgl, swiftshader)"
            )
        }
    };
    let resolved_gpu = resolve_gpu_backend(requested_gpu, &report);

    let img_dir = paths.image_dir(&instance.image_id);
    let inst_dir = paths.instance_dir(instance.id);
    let overlay_erofs_mounts = OverlayManager::new(paths.clone())
        .and_then(|mgr| mgr.enabled_overlay_mounts())
        .unwrap_or_default()
        .into_iter()
        .map(|(rec, path)| OverlayMount { id: rec.id, path })
        .collect();
    let artifacts = LaunchArtifacts {
        kernel_path: img_dir.join("vmlinuz"),
        initrd_path: img_dir.join("initrd.img"),
        system_erofs_path: img_dir.join("system.erofs"),
        vendor_erofs_path: img_dir.join("vendor.erofs"),
        userdata_disk_path: inst_dir.join("userdata.qcow2"),
        overlay_erofs_mounts,
        qmp_socket_path: paths.runtime_dir.join(format!("qmp-{}.sock", instance.id)),
        display_dbus_addr: Some(format!(
            "unix:path={}",
            paths
                .runtime_dir
                .join(format!("display-{}.sock", instance.id))
                .display()
        )),
        virtiofs_socket_path: None,
        passt_socket_path: None,
        resolved_gpu,
    };

    let args = build_qemu_args(instance, &artifacts)?;
    println!(
        "Dry-run QEMU command for '{}' ({}):",
        instance.name, instance.id
    );
    println!("  resolved GPU : {}", resolved_gpu.label());
    println!("qemu-system-x86_64 \\");
    for arg in args {
        println!("  {arg} \\");
    }
    Ok(())
}

fn make_image_manager(
    paths: CosmoDroidPaths,
    catalog_url: Option<String>,
) -> Result<HttpImageManager> {
    if let Some(url) = catalog_url {
        Ok(HttpImageManager::with_catalog_url(paths, url)?)
    } else {
        Ok(HttpImageManager::new(paths)?)
    }
}

pub(crate) fn resolve_instance(repo: &ConfigRepository, target: &str) -> Result<InstanceConfig> {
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
