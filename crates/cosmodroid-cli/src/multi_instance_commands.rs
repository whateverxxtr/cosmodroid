//! Phase 7 CLI handlers for multi-instance configuration, Eco-Mode, groups, snapshots,
//! live telemetry & OOM budget, Multi-Instance Sync, virtual sensors, layouts, and `crosvm` dry-run.

use anyhow::{Context, Result, bail};
use cosmodroid_core::{
    ConfigRepository, CosmoDroidPaths, DeviceProfile, EcoModePolicy, GeoLocation, GpuBackend,
    HypervisorKind, InstanceConfig, InstanceLayoutPreset, evaluate_resource_budget,
};
use cosmodroid_daemon::DaemonClient;
use cosmodroid_doctor::run_diagnostics;
use cosmodroid_hypervisor::{
    LaunchArtifacts, OverlayMount, build_crosvm_args, build_qemu_args, create_snapshot,
    delete_snapshot, list_snapshots, resolve_gpu_backend, restore_snapshot,
};
use cosmodroid_image::{HttpImageManager, OverlayManager};
use cosmodroid_proto::{DaemonRequest, DaemonResponse};

use crate::commands::resolve_instance;
use crate::{ConfigureInstanceArgs, SensorAction, SnapshotAction, SyncAction};

pub fn print_hypervisor_dry_run(
    paths: &CosmoDroidPaths,
    instance: &InstanceConfig,
    gpu_override: Option<&str>,
    hypervisor_override: Option<&str>,
) -> Result<()> {
    let report = run_diagnostics();
    let requested_gpu = match gpu_override {
        Some(raw) => GpuBackend::parse(raw).with_context(|| {
            format!(
                "unknown GPU backend '{raw}' (expected: auto, venus, gfxstream, virgl, swiftshader)"
            )
        })?,
        None => instance.gpu_backend,
    };
    let effective_hv = match hypervisor_override {
        Some(raw) => HypervisorKind::parse(raw)
            .with_context(|| format!("unknown hypervisor '{raw}' (expected: qemu, crosvm)"))?,
        None => instance.hypervisor,
    };
    let resolved_gpu = resolve_gpu_backend(requested_gpu, &report);

    let img_dir = paths.image_dir(&instance.image_id);
    let inst_dir = paths.instance_dir(instance.id);
    let img_mgr = HttpImageManager::new(paths.clone()).ok();
    let api_level = img_mgr
        .as_ref()
        .and_then(|mgr| mgr.load_installed_manifest(&instance.image_id).ok())
        .map_or(instance.device_profile.sdk_version, |m| m.android_api_level);
    let boot_iso_path = img_mgr
        .as_ref()
        .and_then(|mgr| mgr.resolve_boot_files(&instance.image_id).ok())
        .and_then(|b| b.boot_iso_path);
    let overlay_erofs_mounts = OverlayManager::new(paths.clone())
        .and_then(|mgr| mgr.compatible_overlays_for(api_level, &instance.disabled_overlays))
        .unwrap_or_default()
        .into_iter()
        .map(|(rec, path)| OverlayMount { id: rec.id, path })
        .collect();

    let ctrl_socket = match effective_hv {
        HypervisorKind::Qemu => paths.runtime_dir.join(format!("qmp-{}.sock", instance.id)),
        HypervisorKind::Crosvm => paths.crosvm_control_socket(instance.id),
    };
    let artifacts = LaunchArtifacts {
        kernel_path: img_dir.join("vmlinuz"),
        initrd_path: img_dir.join("initrd.img"),
        system_erofs_path: img_dir.join("system.erofs"),
        vendor_erofs_path: img_dir.join("vendor.erofs"),
        boot_iso_path: boot_iso_path.clone(),
        userdata_disk_path: inst_dir.join("userdata.qcow2"),
        overlay_erofs_mounts,
        qmp_socket_path: ctrl_socket,
        display_dbus_addr: if boot_iso_path.is_some() {
            None
        } else {
            Some(format!(
                "unix:path={}",
                paths
                    .runtime_dir
                    .join(format!("display-{}.sock", instance.id))
                    .display()
            ))
        },
        vnc_socket_path: if boot_iso_path.is_some() {
            Some(paths.runtime_dir.join(format!("vnc-{}.sock", instance.id)))
        } else {
            None
        },
        adb_host_port: Some(
            5555u16
                .saturating_add(u16::try_from(instance.vsock_cid.saturating_sub(10)).unwrap_or(0)),
        ),
        virtiofs_socket_path: None,
        passt_socket_path: None,
        hibernate_resume_path: None,
        webcam_usb: None,
        resolved_gpu,
    };

    let mut preview_cfg = instance.clone();
    preview_cfg.hypervisor = effective_hv;
    let (binary, args) = match effective_hv {
        HypervisorKind::Qemu => (
            "qemu-system-x86_64",
            build_qemu_args(&preview_cfg, &artifacts)?,
        ),
        HypervisorKind::Crosvm => ("crosvm", build_crosvm_args(&preview_cfg, &artifacts)?),
    };

    println!(
        "Dry-run {} command for '{}' ({}):",
        effective_hv.as_str(),
        instance.name,
        instance.id
    );
    println!("  resolved GPU : {}", resolved_gpu.label());
    println!("  effective FPS: {} Hz", instance.effective_fps_cap());
    println!("{binary} \\");
    for arg in args {
        println!("  {arg} \\");
    }
    Ok(())
}

pub async fn handle_configure_instance(
    paths: &CosmoDroidPaths,
    repo: &ConfigRepository,
    args: ConfigureInstanceArgs,
) -> Result<()> {
    let mut instance = resolve_instance(repo, &args.target)?;
    if let Some(vcpus) = args.vcpus {
        instance.resources.vcpus = vcpus;
    }
    if let Some(ram) = args.ram_mib {
        instance.resources.memory_mib = ram;
    }
    if let Some(fps) = args.fps_limit {
        instance.fps_limit = fps;
    }
    if let Some(w) = args.width {
        instance.display.width = w;
    }
    if let Some(h) = args.height {
        instance.display.height = h;
    }
    if let Some(dpi) = args.dpi {
        instance.display.dpi = dpi;
    }
    if let Some(profile_id) = &args.profile {
        let chosen = DeviceProfile::built_in_presets()
            .into_iter()
            .find(|p| p.id == *profile_id)
            .with_context(|| format!("unknown device profile '{profile_id}'"))?;
        instance.device_profile = chosen;
    }
    if let Some(gpu_raw) = &args.gpu {
        instance.gpu_backend =
            GpuBackend::parse(gpu_raw).with_context(|| format!("unknown GPU '{gpu_raw}'"))?;
    }
    if let Some(hv_raw) = &args.hypervisor {
        instance.hypervisor = HypervisorKind::parse(hv_raw)
            .with_context(|| format!("unknown hypervisor '{hv_raw}' (use qemu or crosvm)"))?;
    }
    if let Some(group) = &args.group {
        let trimmed = group.trim();
        instance.group = if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
            None
        } else {
            Some(trimmed.to_string())
        };
    }

    if let Ok(mut client) = DaemonClient::connect(&paths.daemon_socket(), "cosmodroid-cli").await {
        let resp = client
            .call(DaemonRequest::UpdateInstanceConfig {
                instance_id: instance.id.to_string(),
                vcpus: args.vcpus,
                memory_mib: args.ram_mib,
                fps_limit: args.fps_limit,
                display_width: args.width,
                display_height: args.height,
                display_dpi: args.dpi,
                device_profile_id: args.profile,
                gpu_backend: args.gpu,
                hypervisor: args.hypervisor,
                group: args.group.map(|g| {
                    let t = g.trim().to_string();
                    if t.is_empty() || t.eq_ignore_ascii_case("none") {
                        None
                    } else {
                        Some(t)
                    }
                }),
            })
            .await?;
        match resp {
            DaemonResponse::InstanceUpdated { summary } => {
                println!(
                    "Updated '{}' (engine: {}, {} vCPU, {} MiB, {} FPS, group: {})",
                    summary.name,
                    summary.hypervisor,
                    summary.vcpus,
                    summary.memory_mib,
                    summary.fps_limit,
                    summary.group.as_deref().unwrap_or("-")
                );
                return Ok(());
            }
            DaemonResponse::Error { code, message } => {
                bail!("configure failed ({code}): {message}")
            }
            _ => {}
        }
    }

    repo.save_instance(&instance)?;
    println!(
        "Updated '{}' (engine: {}, {} vCPU, {} MiB, {} FPS, group: {})",
        instance.name,
        instance.hypervisor.as_str(),
        instance.resources.vcpus,
        instance.resources.memory_mib,
        instance.fps_limit,
        instance.group.as_deref().unwrap_or("-")
    );
    Ok(())
}

pub async fn handle_instance_advanced(
    paths: &CosmoDroidPaths,
    repo: &ConfigRepository,
    action: crate::InstanceAction,
) -> Result<()> {
    match action {
        crate::InstanceAction::Configure(args) => {
            handle_configure_instance(paths, repo, *args).await
        }
        crate::InstanceAction::Eco {
            target,
            on,
            off,
            fps,
            policy,
            mute,
            no_mute,
        } => {
            let mute_opt = if mute {
                Some(true)
            } else if no_mute {
                Some(false)
            } else {
                None
            };
            handle_eco_mode(
                paths,
                repo,
                EcoCliArgs {
                    target: &target,
                    on,
                    off,
                    fps,
                    policy: policy.as_deref(),
                    mute: mute_opt,
                },
            )
            .await
        }
        crate::InstanceAction::Group {
            group,
            action,
            stagger_secs,
        } => handle_group_batch(paths, &group, &action, stagger_secs).await,
        crate::InstanceAction::Snapshot { action } => handle_snapshot(paths, repo, action).await,
        crate::InstanceAction::Telemetry => handle_telemetry(paths, repo).await,
        crate::InstanceAction::Layout {
            preset,
            width,
            height,
            group,
        } => handle_layout(repo, &preset, width, height, group.as_deref()),
        crate::InstanceAction::DryRun {
            target,
            gpu,
            hypervisor,
        } => {
            let instance = resolve_instance(repo, &target)?;
            print_hypervisor_dry_run(paths, &instance, gpu.as_deref(), hypervisor.as_deref())
        }
        _ => unreachable!("handled in commands::handle_instance"),
    }
}

struct EcoCliArgs<'a> {
    target: &'a str,
    on: bool,
    off: bool,
    fps: Option<u32>,
    policy: Option<&'a str>,
    mute: Option<bool>,
}

async fn handle_eco_mode(
    paths: &CosmoDroidPaths,
    repo: &ConfigRepository,
    args: EcoCliArgs<'_>,
) -> Result<()> {
    let EcoCliArgs {
        target,
        on,
        off,
        fps,
        policy,
        mute,
    } = args;
    if on == off {
        bail!("specify exactly one of --on or --off");
    }
    let mut instance = resolve_instance(repo, target)?;
    if let Ok(mut client) = DaemonClient::connect(&paths.daemon_socket(), "cosmodroid-cli").await {
        match client
            .call(DaemonRequest::SetEcoMode {
                instance_id: instance.id.to_string(),
                enabled: on,
                target_fps: fps,
                mute_audio: mute,
                policy: policy.map(ToOwned::to_owned),
            })
            .await?
        {
            DaemonResponse::InstanceUpdated { summary } => {
                println!(
                    "Eco-Mode {} for '{}' (target {} FPS)",
                    if summary.eco_mode_enabled {
                        "ON"
                    } else {
                        "OFF"
                    },
                    summary.name,
                    if summary.eco_mode_enabled {
                        summary.eco_target_fps
                    } else {
                        summary.fps_limit
                    }
                );
                return Ok(());
            }
            DaemonResponse::Error { code, message } => bail!("eco failed ({code}): {message}"),
            _ => {}
        }
    }

    instance.eco_mode.enabled = on;
    if let Some(cap) = fps {
        instance.eco_mode.target_fps = cap;
    }
    if let Some(m) = mute {
        instance.eco_mode.mute_audio = m;
    }
    if let Some(raw_p) = policy {
        instance.eco_mode.policy = EcoModePolicy::parse(raw_p)
            .with_context(|| format!("unknown eco-mode policy '{raw_p}' (use throttle|pause)"))?;
    }
    instance.eco_mode = instance.eco_mode.normalized();
    repo.save_instance(&instance)?;
    println!(
        "Eco-Mode {} for '{}' (effective {} FPS, policy: {})",
        if on { "ON" } else { "OFF" },
        instance.name,
        instance.effective_fps_cap(),
        instance.eco_mode.policy.as_str()
    );
    Ok(())
}

pub async fn handle_group_batch(
    paths: &CosmoDroidPaths,
    group: &str,
    action: &str,
    stagger_secs: Option<u64>,
) -> Result<()> {
    let mut client = DaemonClient::connect(&paths.daemon_socket(), "cosmodroid-cli")
        .await
        .context("start `cosmodroid-daemon` to run batch group operations")?;
    match client
        .call(DaemonRequest::BatchGroupAction {
            group: group.to_string(),
            action: action.to_string(),
            stagger_delay_secs: stagger_secs,
        })
        .await?
    {
        DaemonResponse::BatchResult {
            group,
            action,
            succeeded,
            failed,
        } => {
            println!("Group '{group}' batch '{action}':");
            println!(
                "  succeeded ({}): {}",
                succeeded.len(),
                succeeded.join(", ")
            );
            if !failed.is_empty() {
                println!("  failed ({}): {}", failed.len(), failed.join("; "));
            }
            Ok(())
        }
        DaemonResponse::Error { code, message } => bail!("batch failed ({code}): {message}"),
        other => bail!("unexpected daemon reply: {other:?}"),
    }
}

pub async fn handle_snapshot(
    paths: &CosmoDroidPaths,
    repo: &ConfigRepository,
    action: SnapshotAction,
) -> Result<()> {
    match action {
        SnapshotAction::Create {
            target,
            name,
            description,
        } => {
            let inst = resolve_instance(repo, &target)?;
            let snaps_dir = paths.instance_snapshots_dir(inst.id);
            let disk = paths.instance_dir(inst.id).join("userdata.qcow2");
            let info = create_snapshot(&snaps_dir, &disk, &name, description).await?;
            println!(
                "Created snapshot '{}' for '{}' ({} bytes)",
                info.name, inst.name, info.size_bytes
            );
        }
        SnapshotAction::List { target } => {
            let inst = resolve_instance(repo, &target)?;
            let items = list_snapshots(&paths.instance_snapshots_dir(inst.id)).await?;
            if items.is_empty() {
                println!("No snapshots saved for '{}'.", inst.name);
            } else {
                println!("Snapshots for '{}':", inst.name);
                for s in items {
                    println!(
                        "  {:<20} | {:>10} B | {} | {}",
                        s.name,
                        s.size_bytes,
                        s.created_at.format("%Y-%m-%d %H:%M"),
                        s.description
                    );
                }
            }
        }
        SnapshotAction::Restore { target, name } => {
            let inst = resolve_instance(repo, &target)?;
            let snaps_dir = paths.instance_snapshots_dir(inst.id);
            let disk = paths.instance_dir(inst.id).join("userdata.qcow2");
            let info = restore_snapshot(&snaps_dir, &disk, &name).await?;
            println!("Restored snapshot '{}' onto '{}'", info.name, inst.name);
        }
        SnapshotAction::Delete { target, name } => {
            let inst = resolve_instance(repo, &target)?;
            delete_snapshot(&paths.instance_snapshots_dir(inst.id), &name).await?;
            println!("Deleted snapshot '{name}' from '{}'", inst.name);
        }
    }
    Ok(())
}

pub async fn handle_telemetry(paths: &CosmoDroidPaths, repo: &ConfigRepository) -> Result<()> {
    if let Ok(mut client) = DaemonClient::connect(&paths.daemon_socket(), "cosmodroid-cli").await
        && let DaemonResponse::TelemetryReport { instances, budget } =
            client.call(DaemonRequest::GetTelemetry).await?
    {
        println!("Live Multi-Instance Telemetry:");
        for t in instances {
            println!(
                "  {:<18} | {:<7} | {:<6} | RSS {:>5} / {:>5} MiB | CPU {:>3}% | {:>3} FPS | Eco: {}",
                t.name,
                t.state,
                t.hypervisor,
                t.rss_mib,
                t.allocated_ram_mib,
                t.cpu_percent,
                t.effective_fps_cap,
                if t.eco_mode_enabled { "ON" } else { "off" }
            );
        }
        println!(
            "Host RAM Budget : {} / {} MiB ({}%) | Running: {} | OOM Guard: {} | Eco Rec: {}",
            budget.allocated_ram_mib,
            budget.host_total_ram_mib,
            budget.utilization_percent,
            budget.running_instances,
            if budget.over_budget { "WARNING" } else { "OK" },
            if budget.recommend_eco_mode {
                "YES"
            } else {
                "no"
            }
        );
        return Ok(());
    }

    // Offline summary using saved instance configs + live host diagnostics
    let report = run_diagnostics();
    let instances = repo.list_instances()?;
    let total_alloc: u64 = instances
        .iter()
        .map(|i| u64::from(i.resources.memory_mib))
        .sum();
    let budget = evaluate_resource_budget(report.total_host_ram_mib, total_alloc, 0, 0, 80);
    println!("Instance Resource Summary (daemon offline):");
    for i in &instances {
        println!(
            "  {:<18} | {:<6} | {} vCPU | {:>5} MiB | {:>3} FPS | Group: {} | Eco: {}",
            i.name,
            i.hypervisor.as_str(),
            i.resources.vcpus,
            i.resources.memory_mib,
            i.effective_fps_cap(),
            i.group.as_deref().unwrap_or("-"),
            if i.eco_mode.enabled { "ON" } else { "off" }
        );
    }
    println!(
        "Host RAM Total: {} MiB | Configured Sum: {} MiB ({}%)",
        budget.host_total_ram_mib, budget.allocated_ram_mib, budget.utilization_percent
    );
    Ok(())
}

pub fn handle_layout(
    repo: &ConfigRepository,
    preset_raw: &str,
    width: u32,
    height: u32,
    group: Option<&str>,
) -> Result<()> {
    let preset = InstanceLayoutPreset::parse(preset_raw).with_context(|| {
        format!("unknown layout preset '{preset_raw}' (use 2x2|3x2|main_and_side|cascade)")
    })?;
    let instances: Vec<_> = repo
        .list_instances()?
        .into_iter()
        .filter(|i| {
            group.is_none_or(|g| {
                g.eq_ignore_ascii_case("all")
                    || i.group
                        .as_deref()
                        .is_some_and(|ig| ig.eq_ignore_ascii_case(g))
            })
        })
        .collect();
    let rects = preset.compute_window_rects(instances.len(), width, height);
    println!("COSMIC Auto-Arrange Layout ({preset_raw}, {width}x{height}):");
    for (inst, (x, y, w, h)) in instances.iter().zip(rects) {
        println!(
            "  {:<20} ({}) -> pos=({x}, {y}) size={w}x{h}",
            inst.name, inst.id
        );
    }
    Ok(())
}

pub async fn handle_sync(action: SyncAction) -> Result<()> {
    let paths = CosmoDroidPaths::resolve()?;
    let repo = ConfigRepository::new(paths.clone());
    let mut client = DaemonClient::connect(&paths.daemon_socket(), "cosmodroid-cli")
        .await
        .context("start `cosmodroid-daemon` to manage Multi-Instance Sync")?;

    let resp = match action {
        SyncAction::Status => client.call(DaemonRequest::GetSyncStatus).await?,
        SyncAction::Start {
            leader,
            followers,
            jitter_ms,
            no_keyboard,
            no_touch,
            exclude_pkg,
        } => {
            let leader_inst = resolve_instance(&repo, &leader)?;
            let mut follower_ids = Vec::with_capacity(followers.len());
            for f in followers {
                follower_ids.push(resolve_instance(&repo, &f)?.id.to_string());
            }
            client
                .call(DaemonRequest::ConfigureSync {
                    active: true,
                    leader_id: leader_inst.id.to_string(),
                    follower_ids,
                    jitter_ms,
                    mirror_keyboard: !no_keyboard,
                    mirror_touch: !no_touch,
                    excluded_packages: exclude_pkg,
                })
                .await?
        }
        SyncAction::Stop => client.call(DaemonRequest::StopSync).await?,
    };

    match resp {
        DaemonResponse::SyncStatus { status } => {
            println!(
                "Multi-Instance Sync: {} | leader: {} | followers: {} | jitter: {}ms | touch: {} | keys: {}",
                if status.active { "ACTIVE" } else { "inactive" },
                status.leader_id.as_deref().unwrap_or("-"),
                status.follower_ids.len(),
                status.jitter_ms,
                status.mirror_touch,
                status.mirror_keyboard
            );
            Ok(())
        }
        DaemonResponse::Error { code, message } => bail!("sync failed ({code}): {message}"),
        other => bail!("unexpected daemon reply: {other:?}"),
    }
}

pub async fn handle_sensor(action: SensorAction) -> Result<()> {
    let paths = CosmoDroidPaths::resolve()?;
    let repo = ConfigRepository::new(paths.clone());

    match action {
        SensorAction::Presets => {
            println!("Built-in GPS presets:");
            for (slug, loc) in GeoLocation::built_in_presets() {
                println!(
                    "  {:<15} | lat={:.4}, lon={:.4}, alt={}m",
                    slug,
                    loc.latitude_deg(),
                    loc.longitude_deg(),
                    loc.altitude_m
                );
            }
            Ok(())
        }
        SensorAction::Gps {
            target,
            preset,
            lat,
            lon,
            alt,
        } => handle_sensor_gps(&paths, &repo, &target, preset.as_deref(), lat, lon, alt).await,
        SensorAction::Battery {
            target,
            level,
            charging,
            discharging,
        } => handle_sensor_battery(&paths, &repo, &target, level, charging, discharging).await,
        SensorAction::Airplane { target, on, off } => {
            if on == off {
                bail!("specify exactly one of --on or --off");
            }
            let mut inst = resolve_instance(&repo, &target)?;
            inst.sensors.airplane_mode = on;
            repo.save_instance(&inst)?;
            if let Ok(mut client) =
                DaemonClient::connect(&paths.daemon_socket(), "cosmodroid-cli").await
            {
                let _ = client
                    .call(DaemonRequest::SetAirplaneMode {
                        instance_id: inst.id.to_string(),
                        enabled: on,
                    })
                    .await;
            }
            println!(
                "Set airplane mode for '{}' -> {}",
                inst.name,
                if on { "ON" } else { "OFF" }
            );
            Ok(())
        }
    }
}

async fn handle_sensor_gps(
    paths: &CosmoDroidPaths,
    repo: &ConfigRepository,
    target: &str,
    preset: Option<&str>,
    lat: Option<f64>,
    lon: Option<f64>,
    alt: f64,
) -> Result<()> {
    let mut inst = resolve_instance(repo, target)?;
    let loc = if let Some(name) = preset {
        GeoLocation::preset_by_name(name).with_context(|| {
            format!("unknown GPS preset '{name}' (run `cosmodroid sensor presets`)")
        })?
    } else {
        let latitude = lat.context("provide --preset <CITY> or --lat and --lon")?;
        let longitude = lon.context("provide --lon alongside --lat")?;
        GeoLocation::from_degrees(latitude, longitude, alt)
    };
    inst.sensors.location = Some(loc);
    repo.save_instance(&inst)?;
    if let Ok(mut client) = DaemonClient::connect(&paths.daemon_socket(), "cosmodroid-cli").await {
        let _ = client
            .call(DaemonRequest::SimulateLocation {
                instance_id: inst.id.to_string(),
                latitude_e6: loc.latitude_e6,
                longitude_e6: loc.longitude_e6,
                altitude_m: loc.altitude_m,
            })
            .await;
    }
    println!(
        "Set GPS location for '{}' -> {:.5}, {:.5} ({}m)",
        inst.name,
        loc.latitude_deg(),
        loc.longitude_deg(),
        loc.altitude_m
    );
    Ok(())
}

async fn handle_sensor_battery(
    paths: &CosmoDroidPaths,
    repo: &ConfigRepository,
    target: &str,
    level: u8,
    charging: bool,
    discharging: bool,
) -> Result<()> {
    let mut inst = resolve_instance(repo, target)?;
    let is_charging = if discharging {
        false
    } else {
        charging || inst.sensors.battery_charging
    };
    inst.sensors.battery_percent = level.min(100);
    inst.sensors.battery_charging = is_charging;
    repo.save_instance(&inst)?;
    if let Ok(mut client) = DaemonClient::connect(&paths.daemon_socket(), "cosmodroid-cli").await {
        let _ = client
            .call(DaemonRequest::SimulateBattery {
                instance_id: inst.id.to_string(),
                level_percent: inst.sensors.battery_percent,
                charging: is_charging,
            })
            .await;
    }
    println!(
        "Set battery for '{}' -> {}% ({})",
        inst.name,
        inst.sensors.battery_percent,
        if is_charging {
            "charging"
        } else {
            "discharging"
        }
    );
    Ok(())
}
