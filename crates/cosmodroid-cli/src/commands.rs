//! Command implementations for `config`, `instance`, `image`, and `daemon` subcommands.

use std::collections::HashSet;
use std::path::Path;

use anyhow::{Context, Result, bail};
use chrono::Utc;
use cosmodroid_core::{
    AndroidAbi, ConfigRepository, CosmoDroidPaths, DeviceProfile, HypervisorKind, ImageChannel,
    ImageManifest, InstanceConfig,
};
use cosmodroid_daemon::DaemonClient;
use cosmodroid_hypervisor::clone_userdata_cow;
use cosmodroid_image::{
    DownloadProgress, ErofsReleaseInput, HttpImageManager, ImageManager, build_release_bundle,
    export_offline_bundle, generate_signing_keypair, import_offline_bundle_verified,
    sign_manifest_file, verify_installed_image, verify_manifest_file, write_keypair_files,
};
use cosmodroid_proto::{DaemonRequest, DaemonResponse};
use semver::Version;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::multi_instance_commands;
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
        ImageAction::Catalog {
            catalog_url,
            channel,
        } => show_image_catalog(paths, catalog_url, channel.as_deref()).await?,
        ImageAction::Updates {
            channel,
            catalog_url,
        } => check_image_updates_cli(paths, channel.as_deref(), catalog_url).await?,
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
        ImageAction::Verify {
            image_id,
            public_key,
        } => verify_image_cli(&paths, &image_id, public_key.as_deref()).await?,
        ImageAction::Remove { image_id } => remove_image_cli(&paths, &image_id)?,
        ImageAction::Prune => prune_images_cli(&paths)?,
        ImageAction::Keygen { out_dir } => {
            let pair = generate_signing_keypair();
            let (priv_path, pub_path) = write_keypair_files(&out_dir, &pair)?;
            println!("Generated Ed25519 release signing keypair:");
            println!("  private key (0600) : {}", priv_path.display());
            println!("  public key         : {}", pub_path.display());
            println!("  public key hex     : {}", pair.public_key_hex);
        }
        ImageAction::ImportOffline {
            bundle_dir,
            public_key,
        } => {
            paths.ensure_all()?;
            let manifest =
                import_offline_bundle_verified(&paths, &bundle_dir, public_key.as_deref()).await?;
            println!(
                "Imported offline EROFS image '{}' (Android {}, v{}) into {}.",
                manifest.id,
                manifest.android_version,
                manifest.release_version,
                paths.image_dir(&manifest.id).display()
            );
        }
        ImageAction::ExportOffline {
            image_id,
            out,
            compress_zstd,
            zstd_level,
        } => {
            let manifest =
                export_offline_bundle(&paths, &image_id, &out, compress_zstd, zstd_level).await?;
            println!(
                "Exported offline EROFS bundle '{}' ({} artifacts) to {}.",
                manifest.id,
                manifest.artifacts.len(),
                out.display()
            );
        }
        ImageAction::BuildManifest(args) => build_image_manifest(*args).await?,
    }
    Ok(())
}

async fn show_image_catalog(
    paths: CosmoDroidPaths,
    catalog_url: Option<String>,
    channel_override: Option<&str>,
) -> Result<()> {
    let mgr = make_image_manager(paths, catalog_url)?;
    let items = if let Some(ch_raw) = channel_override {
        let ch = parse_channel(ch_raw)?;
        mgr.fetch_catalog_for_channel(ch).await?
    } else {
        mgr.fetch_catalog().await?
    };
    for m in items {
        println!(
            "{:<24} | Android {} (API {}) | {:<7} | ~{} MiB download",
            m.id,
            m.android_version,
            m.android_api_level,
            m.channel.as_str(),
            m.total_download_bytes() / (1024 * 1024)
        );
    }
    Ok(())
}

async fn check_image_updates_cli(
    paths: CosmoDroidPaths,
    channel_override: Option<&str>,
    catalog_url: Option<String>,
) -> Result<()> {
    let channel = if let Some(raw) = channel_override {
        parse_channel(raw)?
    } else {
        ConfigRepository::new(paths.clone())
            .load_global_config()
            .map_or(ImageChannel::Stable, |g| g.image_channel)
    };
    let mgr = make_image_manager(paths, catalog_url)?;
    let updates = mgr.check_image_updates(channel).await?;
    if updates.is_empty() {
        println!(
            "All installed Android images are up to date on channel '{}'.",
            channel.as_str()
        );
        return Ok(());
    }
    for u in updates {
        println!(
            "{:<24} | v{} -> v{} ({}) | changed: {} | incremental download: {} KiB",
            u.image_id,
            u.installed_version,
            u.available_version,
            u.channel.as_str(),
            u.changed_artifacts.join(", "),
            u.incremental_download_bytes / 1024
        );
    }
    Ok(())
}

async fn verify_image_cli(
    paths: &CosmoDroidPaths,
    image_id: &str,
    public_key: Option<&str>,
) -> Result<()> {
    let mgr = HttpImageManager::new(paths.clone())?;
    let manifest = mgr.load_installed_manifest(image_id)?;
    if let Some(pk) = public_key {
        let manifest_path = paths.image_dir(image_id).join("manifest.json");
        verify_manifest_file(&manifest_path, pk)?;
        println!("OK: Ed25519 detached signature verified for '{image_id}'.");
    }
    verify_installed_image(paths, &manifest).await?;
    println!(
        "OK: all {} artifacts for '{}' passed SHA-256 verification.",
        manifest.artifacts.len(),
        manifest.id
    );
    Ok(())
}

fn remove_image_cli(paths: &CosmoDroidPaths, image_id: &str) -> Result<()> {
    let repo = ConfigRepository::new(paths.clone());
    let referencing: Vec<String> = repo
        .list_instances()?
        .into_iter()
        .filter(|i| i.image_id == image_id)
        .map(|i| i.name)
        .collect();
    if !referencing.is_empty() {
        bail!(
            "refusing to remove image '{image_id}': still used by instance(s): {}",
            referencing.join(", ")
        );
    }
    let mgr = HttpImageManager::new(paths.clone())?;
    if mgr.remove_image(image_id)? {
        println!("Removed Android image '{image_id}'.");
    } else {
        println!("Image '{image_id}' is not installed.");
    }
    Ok(())
}

fn prune_images_cli(paths: &CosmoDroidPaths) -> Result<()> {
    let repo = ConfigRepository::new(paths.clone());
    let in_use: HashSet<String> = repo
        .list_instances()?
        .into_iter()
        .map(|i| i.image_id)
        .collect();
    let mgr = HttpImageManager::new(paths.clone())?;
    let mut removed = Vec::new();
    for manifest in mgr.list_installed_manifests()? {
        if !in_use.contains(&manifest.id) && mgr.remove_image(&manifest.id)? {
            removed.push(manifest.id);
        }
    }
    if removed.is_empty() {
        println!("No unused Android images found.");
    } else {
        println!(
            "Pruned {} unused image(s): {}",
            removed.len(),
            removed.join(", ")
        );
    }
    Ok(())
}

fn parse_channel(raw: &str) -> Result<ImageChannel> {
    ImageChannel::parse(raw)
        .with_context(|| format!("unknown channel '{raw}' (expected stable, beta, or nightly)"))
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
            "{:<24} | Android {} (API {}) | v{} | {:<7} | {} MiB on disk",
            m.id,
            m.android_version,
            m.android_api_level,
            m.release_version,
            m.channel.as_str(),
            m.total_disk_bytes() / (1024 * 1024)
        );
    }
    Ok(())
}

async fn build_image_manifest(args: crate::BuildManifestArgs) -> Result<()> {
    let release_version = Version::parse(&args.release_version)
        .with_context(|| format!("invalid semver '{}'", args.release_version))?;
    let channel = parse_channel(&args.channel)?;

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

    if let Some(sign_key) = &args.sign_key {
        let sig_path = sign_manifest_file(&args.out.join("manifest.json"), sign_key)?;
        println!("Signed manifest with Ed25519 -> {}", sig_path.display());
    }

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
            hypervisor,
            group,
        } => create_instance(
            &repo,
            name,
            image,
            &profile,
            vcpus,
            ram_mib,
            hypervisor.as_deref(),
            group,
        )?,
        InstanceAction::Show { target } => {
            let instance = resolve_instance(&repo, &target)?;
            let pretty = ron::ser::PrettyConfig::new().struct_names(true);
            println!("{}", ron::ser::to_string_pretty(&instance, pretty)?);
        }
        InstanceAction::Clone { source, new_name } => {
            clone_instance_cli(&paths, &repo, &source, new_name).await?;
        }
        InstanceAction::Reset { target } => {
            reset_instance_cli(&paths, &repo, &target).await?;
        }
        InstanceAction::Overlay {
            target,
            overlay_id,
            enable,
            disable,
        } => {
            toggle_instance_overlay_cli(&repo, &target, &overlay_id, enable, disable)?;
        }
        InstanceAction::Delete { target } => {
            let instance = resolve_instance(&repo, &target)?;
            repo.delete_instance(instance.id)?;
            println!("Deleted instance '{}' ({})", instance.name, instance.id);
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
        other => multi_instance_commands::handle_instance_advanced(&paths, &repo, other).await?,
    }
    Ok(())
}

async fn clone_instance_cli(
    paths: &CosmoDroidPaths,
    repo: &ConfigRepository,
    source_target: &str,
    new_name: String,
) -> Result<()> {
    let source = resolve_instance(repo, source_target)?;
    let cid = repo.allocate_next_vsock_cid()?;
    let mut cloned = source.clone();
    cloned.id = Uuid::new_v4();
    cloned.name = new_name;
    cloned.vsock_cid = cid;
    cloned.created_at = Utc::now();
    repo.save_instance(&cloned)?;

    let src_disk = paths.instance_dir(source.id).join("userdata.qcow2");
    if src_disk.is_file() {
        let dst_disk = paths.instance_dir(cloned.id).join("userdata.qcow2");
        if clone_userdata_cow(&src_disk, &dst_disk).await.is_err() {
            tokio::fs::copy(&src_disk, &dst_disk).await?;
        }
    }
    println!(
        "Cloned '{}' -> '{}' (id: {}, vsock_cid: {})",
        source.name, cloned.name, cloned.id, cloned.vsock_cid
    );
    Ok(())
}

async fn reset_instance_cli(
    paths: &CosmoDroidPaths,
    repo: &ConfigRepository,
    target: &str,
) -> Result<()> {
    let instance = resolve_instance(repo, target)?;
    let disk = paths.instance_dir(instance.id).join("userdata.qcow2");
    if disk.exists() {
        tokio::fs::remove_file(&disk).await?;
        println!(
            "Factory-reset '{}' ({}): removed userdata.qcow2.",
            instance.name, instance.id
        );
    } else {
        println!(
            "Instance '{}' ({}) already has clean userdata.",
            instance.name, instance.id
        );
    }
    Ok(())
}

fn toggle_instance_overlay_cli(
    repo: &ConfigRepository,
    target: &str,
    overlay_id: &str,
    enable: bool,
    disable: bool,
) -> Result<()> {
    if enable == disable {
        bail!("specify exactly one of --enable or --disable");
    }
    let mut instance = resolve_instance(repo, target)?;
    instance.disabled_overlays.retain(|id| id != overlay_id);
    if disable {
        instance.disabled_overlays.push(overlay_id.to_string());
        instance.disabled_overlays.sort();
    }
    repo.save_instance(&instance)?;
    println!(
        "{} overlay '{}' for instance '{}' ({}).",
        if disable { "Disabled" } else { "Enabled" },
        overlay_id,
        instance.name,
        instance.id
    );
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
            "{} | {:<18} | {:<6} | {} | {}x{} | {} vCPU / {} MiB | {} FPS | grp={} | eco={} | cid={}",
            inst.id,
            inst.name,
            inst.hypervisor.as_str(),
            inst.image_id,
            inst.display.width,
            inst.display.height,
            inst.resources.vcpus,
            inst.resources.memory_mib,
            inst.effective_fps_cap(),
            inst.group.as_deref().unwrap_or("-"),
            if inst.eco_mode.enabled { "on" } else { "off" },
            inst.vsock_cid
        );
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn create_instance(
    repo: &ConfigRepository,
    name: String,
    image: String,
    profile: &str,
    vcpus: Option<u32>,
    ram_mib: Option<u32>,
    hypervisor: Option<&str>,
    group: Option<String>,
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
    if let Some(raw_hv) = hypervisor {
        instance.hypervisor = HypervisorKind::parse(raw_hv)
            .with_context(|| format!("unknown hypervisor '{raw_hv}' (expected qemu or crosvm)"))?;
    }
    if let Some(g) = group {
        let trimmed = g.trim();
        if !trimmed.is_empty() {
            instance.group = Some(trimmed.to_string());
        }
    }

    repo.save_instance(&instance)?;
    println!(
        "Created instance '{}' (id: {}, engine: {}, vsock_cid: {}, profile: {}, group: {})",
        instance.name,
        instance.id,
        instance.hypervisor.as_str(),
        instance.vsock_cid,
        instance.device_profile.id,
        instance.group.as_deref().unwrap_or("-")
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
