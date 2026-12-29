//! Phase 7 multi-instance manager handlers for [`Orchestrator`]:
//! hardware profile editing, Eco-Mode, batch group actions with staggered boot,
//! live procfs telemetry & OOM budget guard, proportional Multi-Instance Sync,
//! disk snapshots, virtual sensors, auto-arrange layouts, and Single-App `VirtualDisplay` mode.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use cosmodroid_core::{
    AppShortcutSpec, DeviceProfile, EcoModePolicy, GeoLocation, GpuBackend, HypervisorKind,
    InstanceLayoutPreset, InstanceState, SyncSessionConfig, evaluate_resource_budget,
    scale_touch_coordinate, write_app_shortcut,
};
use cosmodroid_hypervisor::{
    compute_cpu_percent, create_snapshot, delete_snapshot, list_snapshots, restore_snapshot,
    sample_process_telemetry,
};
use cosmodroid_proto::{
    DaemonEvent, DaemonRequest, DaemonResponse, GuestRequest, GuestResponse, GuestTouchPoint,
    InstanceTelemetry, ResourceBudgetInfo, SingleAppWindowInfo, SnapshotSummary, SyncStatusInfo,
    WindowRectInfo,
};
use uuid::Uuid;

use crate::{Orchestrator, invalid_uuid, to_summary};

const LINUX_USER_HZ: u64 = 100;

/// Explicit tri-state patch for an instance's group assignment.
pub(crate) enum GroupPatch {
    Unchanged,
    Clear,
    Set(String),
}

impl GroupPatch {
    #[allow(clippy::option_option)]
    fn from_wire(raw: Option<Option<String>>) -> Self {
        match raw {
            None => Self::Unchanged,
            Some(None) => Self::Clear,
            Some(Some(s)) => {
                let trimmed = s.trim().to_string();
                if trimmed.is_empty() {
                    Self::Clear
                } else {
                    Self::Set(trimmed)
                }
            }
        }
    }
}

/// Partial hardware & metadata updates applied by `DaemonRequest::UpdateInstanceConfig`.
pub(crate) struct InstancePatch {
    pub vcpus: Option<u32>,
    pub memory_mib: Option<u32>,
    pub fps_limit: Option<u32>,
    pub display_width: Option<u32>,
    pub display_height: Option<u32>,
    pub display_dpi: Option<u32>,
    pub device_profile_id: Option<String>,
    pub gpu_backend: Option<String>,
    pub hypervisor: Option<String>,
    pub group: GroupPatch,
}

/// Sync configuration parameters passed to `Orchestrator::handle_configure_sync`.
pub(crate) struct SyncConfigureArgs {
    pub active: bool,
    pub leader_id: String,
    pub follower_ids: Vec<String>,
    pub jitter_ms: u32,
    pub mirror_keyboard: bool,
    pub mirror_touch: bool,
    pub excluded_packages: Vec<String>,
}

impl Orchestrator {
    pub(crate) async fn handle_phase7_request(&self, request: DaemonRequest) -> DaemonResponse {
        match request {
            DaemonRequest::UpdateInstanceConfig {
                instance_id,
                vcpus,
                memory_mib,
                fps_limit,
                display_width,
                display_height,
                display_dpi,
                device_profile_id,
                gpu_backend,
                hypervisor,
                group,
            } => {
                self.handle_update_instance_config(
                    &instance_id,
                    InstancePatch {
                        vcpus,
                        memory_mib,
                        fps_limit,
                        display_width,
                        display_height,
                        display_dpi,
                        device_profile_id,
                        gpu_backend,
                        hypervisor,
                        group: GroupPatch::from_wire(group),
                    },
                )
                .await
            }
            DaemonRequest::SetEcoMode {
                instance_id,
                enabled,
                target_fps,
                mute_audio,
                policy,
            } => {
                self.handle_set_eco_mode(
                    &instance_id,
                    enabled,
                    target_fps,
                    mute_audio,
                    policy.as_deref(),
                )
                .await
            }
            DaemonRequest::SetAllEcoMode {
                enabled,
                group,
                target_fps,
            } => {
                self.handle_set_all_eco_mode(enabled, group.as_deref(), target_fps)
                    .await
            }
            DaemonRequest::BatchGroupAction {
                group,
                action,
                stagger_delay_secs,
            } => {
                self.handle_batch_group_action(&group, &action, stagger_delay_secs)
                    .await
            }
            DaemonRequest::GetTelemetry => self.handle_get_telemetry().await,
            DaemonRequest::GetSyncStatus => self.handle_get_sync_status().await,
            DaemonRequest::ConfigureSync {
                active,
                leader_id,
                follower_ids,
                jitter_ms,
                mirror_keyboard,
                mirror_touch,
                excluded_packages,
            } => {
                self.handle_configure_sync(SyncConfigureArgs {
                    active,
                    leader_id,
                    follower_ids,
                    jitter_ms,
                    mirror_keyboard,
                    mirror_touch,
                    excluded_packages,
                })
                .await
            }
            DaemonRequest::StopSync => self.handle_stop_sync().await,
            other => self.handle_phase7_snapshot_or_sensor_request(other).await,
        }
    }

    async fn handle_phase7_snapshot_or_sensor_request(
        &self,
        request: DaemonRequest,
    ) -> DaemonResponse {
        match request {
            DaemonRequest::CreateSnapshot {
                instance_id,
                name,
                description,
            } => {
                self.handle_create_snapshot(&instance_id, &name, description)
                    .await
            }
            DaemonRequest::ListSnapshots { instance_id } => {
                self.handle_list_snapshots(&instance_id).await
            }
            DaemonRequest::RestoreSnapshot { instance_id, name } => {
                self.handle_restore_snapshot(&instance_id, &name).await
            }
            DaemonRequest::DeleteSnapshot { instance_id, name } => {
                self.handle_delete_snapshot(&instance_id, &name).await
            }
            DaemonRequest::SimulateLocation {
                instance_id,
                latitude_e6,
                longitude_e6,
                altitude_m,
            } => {
                self.handle_simulate_location(&instance_id, latitude_e6, longitude_e6, altitude_m)
                    .await
            }
            DaemonRequest::SimulateBattery {
                instance_id,
                level_percent,
                charging,
            } => {
                self.handle_simulate_battery(&instance_id, level_percent, charging)
                    .await
            }
            DaemonRequest::SetAirplaneMode {
                instance_id,
                enabled,
            } => self.handle_set_airplane_mode(&instance_id, enabled).await,
            DaemonRequest::OpenSingleAppWindow {
                instance_id,
                package_name,
                width,
                height,
                dpi,
                pin_shortcut,
            } => {
                self.handle_open_single_app_window(
                    &instance_id,
                    package_name,
                    width,
                    height,
                    dpi,
                    pin_shortcut,
                )
                .await
            }
            DaemonRequest::CloseSingleAppWindow {
                instance_id,
                display_id,
            } => {
                self.handle_simple_guest_rpc(
                    &instance_id,
                    GuestRequest::CloseVirtualDisplay { display_id },
                )
                .await
            }
            DaemonRequest::ComputeLayout {
                preset,
                screen_width,
                screen_height,
                group,
            } => self.handle_compute_layout(&preset, screen_width, screen_height, group.as_deref()),
            _ => DaemonResponse::Error {
                code: "unsupported_request".into(),
                message: "unhandled daemon request".into(),
            },
        }
    }

    async fn handle_update_instance_config(
        &self,
        instance_id: &str,
        patch: InstancePatch,
    ) -> DaemonResponse {
        let Ok(uuid) = Uuid::parse_str(instance_id) else {
            return invalid_uuid(instance_id);
        };
        let mut cfg = match self.repo.get_instance(uuid) {
            Ok(c) => c,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "not_found".into(),
                    message: err.to_string(),
                };
            }
        };

        let state = self
            .hypervisor
            .state(uuid)
            .await
            .unwrap_or(InstanceState::Stopped);
        let hardware_changed = patch.vcpus.is_some()
            || patch.memory_mib.is_some()
            || patch.hypervisor.is_some()
            || patch.gpu_backend.is_some();
        if hardware_changed && state != InstanceState::Stopped {
            return DaemonResponse::Error {
                code: "instance_running".into(),
                message: "stop the instance before modifying vCPUs, RAM, GPU, or hypervisor".into(),
            };
        }

        if let Err((code, message)) = apply_instance_patch(&mut cfg, patch) {
            return DaemonResponse::Error {
                code: code.into(),
                message,
            };
        }
        if let Err(err) = self.repo.save_instance(&cfg) {
            return DaemonResponse::Error {
                code: "invalid_config".into(),
                message: err.to_string(),
            };
        }

        if state == InstanceState::Running
            && let Ok((mut client, _)) = self.connect_guest(instance_id).await
        {
            let _ = client
                .call(GuestRequest::SetFpsLimit {
                    fps_limit: cfg.effective_fps_cap(),
                    mute_audio: cfg.eco_mode.enabled && cfg.eco_mode.mute_audio,
                })
                .await;
        }

        DaemonResponse::InstanceUpdated {
            summary: to_summary(&cfg, state, &self.host_report),
        }
    }

    pub(crate) async fn handle_set_eco_mode(
        &self,
        instance_id: &str,
        enabled: bool,
        target_fps: Option<u32>,
        mute_audio: Option<bool>,
        policy: Option<&str>,
    ) -> DaemonResponse {
        let Ok(uuid) = Uuid::parse_str(instance_id) else {
            return invalid_uuid(instance_id);
        };
        let mut cfg = match self.repo.get_instance(uuid) {
            Ok(c) => c,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "not_found".into(),
                    message: err.to_string(),
                };
            }
        };

        cfg.eco_mode.enabled = enabled;
        if let Some(fps) = target_fps {
            cfg.eco_mode.target_fps = fps;
        }
        if let Some(mute) = mute_audio {
            cfg.eco_mode.mute_audio = mute;
        }
        if let Some(raw_policy) = policy {
            let Some(parsed) = EcoModePolicy::parse(raw_policy) else {
                return DaemonResponse::Error {
                    code: "invalid_policy".into(),
                    message: format!("unknown eco-mode policy '{raw_policy}'"),
                };
            };
            cfg.eco_mode.policy = parsed;
        }
        cfg.eco_mode = cfg.eco_mode.normalized();

        if let Err(err) = self.repo.save_instance(&cfg) {
            return DaemonResponse::Error {
                code: "storage_error".into(),
                message: err.to_string(),
            };
        }

        let mut state = self
            .hypervisor
            .state(uuid)
            .await
            .unwrap_or(InstanceState::Stopped);
        if cfg.eco_mode.enabled
            && cfg.eco_mode.policy == EcoModePolicy::PauseVm
            && state == InstanceState::Running
            && self.hypervisor.pause(uuid).await.is_ok()
        {
            state = InstanceState::Paused;
            self.broadcast_state(uuid, "paused");
        } else if !cfg.eco_mode.enabled
            && state == InstanceState::Paused
            && self.hypervisor.resume(uuid).await.is_ok()
        {
            state = InstanceState::Running;
            self.broadcast_state(uuid, "running");
        }

        if state == InstanceState::Running
            && let Ok((mut client, _)) = self.connect_guest(instance_id).await
        {
            let _ = client
                .call(GuestRequest::SetFpsLimit {
                    fps_limit: cfg.effective_fps_cap(),
                    mute_audio: cfg.eco_mode.enabled && cfg.eco_mode.mute_audio,
                })
                .await;
        }

        let _ = self.events.send(DaemonEvent::EcoModeChanged {
            instance_id: uuid.to_string(),
            enabled: cfg.eco_mode.enabled,
            target_fps: cfg.effective_fps_cap(),
        });

        DaemonResponse::InstanceUpdated {
            summary: to_summary(&cfg, state, &self.host_report),
        }
    }

    async fn handle_set_all_eco_mode(
        &self,
        enabled: bool,
        group: Option<&str>,
        target_fps: Option<u32>,
    ) -> DaemonResponse {
        let instances = match self.repo.list_instances() {
            Ok(list) => list,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "storage_error".into(),
                    message: err.to_string(),
                };
            }
        };

        let mut succeeded = Vec::new();
        let mut failed = Vec::new();
        for inst in instances {
            if let Some(filter) = group
                && !matches_group(inst.group.as_deref(), filter)
            {
                continue;
            }
            let id = inst.id.to_string();
            match self
                .handle_set_eco_mode(&id, enabled, target_fps, None, None)
                .await
            {
                DaemonResponse::Error { message, .. } => {
                    failed.push(format!("{}: {message}", inst.name));
                }
                _ => succeeded.push(inst.name),
            }
        }

        DaemonResponse::BatchResult {
            group: group.unwrap_or("all").to_string(),
            action: if enabled { "eco_on" } else { "eco_off" }.into(),
            succeeded,
            failed,
        }
    }

    async fn handle_batch_group_action(
        &self,
        group: &str,
        action: &str,
        stagger_delay_secs: Option<u64>,
    ) -> DaemonResponse {
        let instances = match self.repo.list_instances() {
            Ok(list) => list,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "storage_error".into(),
                    message: err.to_string(),
                };
            }
        };
        let matching: Vec<_> = instances
            .into_iter()
            .filter(|inst| matches_group(inst.group.as_deref(), group))
            .collect();
        if matching.is_empty() {
            return DaemonResponse::Error {
                code: "group_empty".into(),
                message: format!("no instances belong to group '{group}'"),
            };
        }

        let delay = stagger_delay_secs.unwrap_or_else(|| {
            self.repo
                .load_global_config()
                .map_or(4, |g| g.stagger_boot_delay_secs)
        });
        let action_norm = action.trim().to_ascii_lowercase();
        let mut succeeded = Vec::new();
        let mut failed = Vec::new();

        for (idx, inst) in matching.iter().enumerate() {
            if idx > 0 && action_norm == "start" && delay > 0 {
                tokio::time::sleep(Duration::from_secs(delay)).await;
            }
            let id = inst.id.to_string();
            let resp = match action_norm.as_str() {
                "start" => self.handle_start_instance(&id).await,
                "stop" => self.handle_stop_instance(&id).await,
                "pause" => self.handle_pause_instance(&id).await,
                "resume" => self.handle_resume_instance(&id).await,
                "eco_on" => self.handle_set_eco_mode(&id, true, None, None, None).await,
                "eco_off" => self.handle_set_eco_mode(&id, false, None, None, None).await,
                _ => {
                    return DaemonResponse::Error {
                        code: "invalid_action".into(),
                        message: format!(
                            "unsupported batch action '{action}' (use start|stop|pause|resume|eco_on|eco_off)"
                        ),
                    };
                }
            };
            match resp {
                DaemonResponse::Error { message, .. } => {
                    failed.push(format!("{}: {message}", inst.name));
                }
                _ => succeeded.push(inst.name.clone()),
            }
        }

        DaemonResponse::BatchResult {
            group: group.to_string(),
            action: action_norm,
            succeeded,
            failed,
        }
    }

    pub(crate) async fn handle_get_telemetry(&self) -> DaemonResponse {
        let instances = match self.repo.list_instances() {
            Ok(list) => list,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "storage_error".into(),
                    message: err.to_string(),
                };
            }
        };
        let warn_pct = self
            .repo
            .load_global_config()
            .map_or(80, |g| g.ram_budget_warn_percent);

        let now = Instant::now();
        let mut prev_samples = self.prev_cpu_samples.lock().await;
        let mut items = Vec::with_capacity(instances.len());
        let mut allocated_ram_mib = 0u64;
        let mut active_rss_mib = 0u64;
        let mut running_count = 0usize;

        for inst in &instances {
            let state = self
                .hypervisor
                .state(inst.id)
                .await
                .unwrap_or(InstanceState::Stopped);
            let is_active = matches!(
                state,
                InstanceState::Running | InstanceState::Paused | InstanceState::Starting
            );
            let pid = if is_active {
                self.hypervisor.pid(inst.id).await
            } else {
                None
            };

            let (rss_mib, cpu_percent, thread_count) = if let Some(p) = pid
                && let Some(sample) = sample_process_telemetry(p)
            {
                let cpu_pct = prev_samples.get(&inst.id).map_or(0, |&(prev_ticks, at)| {
                    let elapsed_ms =
                        u64::try_from(now.saturating_duration_since(at).as_millis()).unwrap_or(0);
                    compute_cpu_percent(
                        prev_ticks,
                        sample.cpu_ticks_total,
                        elapsed_ms,
                        LINUX_USER_HZ,
                        inst.resources.vcpus,
                    )
                });
                prev_samples.insert(inst.id, (sample.cpu_ticks_total, now));
                (sample.rss_mib, cpu_pct, sample.thread_count)
            } else {
                prev_samples.remove(&inst.id);
                (0, 0, 0)
            };

            if is_active {
                running_count += 1;
                allocated_ram_mib =
                    allocated_ram_mib.saturating_add(u64::from(inst.resources.memory_mib));
                active_rss_mib = active_rss_mib.saturating_add(rss_mib);
            }

            items.push(InstanceTelemetry {
                instance_id: inst.id.to_string(),
                name: inst.name.clone(),
                state: format!("{state:?}").to_ascii_lowercase(),
                hypervisor: inst.hypervisor.as_str().to_string(),
                pid,
                allocated_ram_mib: inst.resources.memory_mib,
                rss_mib,
                cpu_percent,
                thread_count,
                effective_fps_cap: inst.effective_fps_cap(),
                eco_mode_enabled: inst.eco_mode.enabled,
            });
        }
        drop(prev_samples);

        let budget = evaluate_resource_budget(
            self.host_report.total_host_ram_mib,
            allocated_ram_mib,
            active_rss_mib,
            running_count,
            warn_pct,
        );

        DaemonResponse::TelemetryReport {
            instances: items,
            budget: ResourceBudgetInfo {
                host_total_ram_mib: budget.host_total_ram_mib,
                allocated_ram_mib: budget.allocated_ram_mib,
                active_rss_mib: budget.active_rss_mib,
                running_instances: budget.running_instances,
                utilization_percent: budget.utilization_percent,
                warn_threshold_percent: budget.warn_threshold_percent,
                over_budget: budget.over_budget,
                recommend_eco_mode: budget.recommend_eco_mode,
            },
        }
    }

    pub(crate) async fn check_and_emit_budget_warning(&self) {
        if let DaemonResponse::TelemetryReport { budget, .. } = self.handle_get_telemetry().await
            && budget.over_budget
        {
            let _ = self.events.send(DaemonEvent::ResourceBudgetWarning {
                utilization_percent: budget.utilization_percent,
                allocated_ram_mib: budget.allocated_ram_mib,
                host_total_ram_mib: budget.host_total_ram_mib,
            });
        }
    }

    async fn handle_get_sync_status(&self) -> DaemonResponse {
        let guard = self.sync_session.lock().await;
        DaemonResponse::SyncStatus {
            status: sync_to_proto(guard.as_ref()),
        }
    }

    async fn handle_configure_sync(&self, args: SyncConfigureArgs) -> DaemonResponse {
        let Ok(leader_uuid) = Uuid::parse_str(&args.leader_id) else {
            return invalid_uuid(&args.leader_id);
        };
        if self.repo.get_instance(leader_uuid).is_err() {
            return DaemonResponse::Error {
                code: "not_found".into(),
                message: format!("leader instance '{}' not found", args.leader_id),
            };
        }

        let mut followers = Vec::new();
        for raw in args.follower_ids {
            let Ok(fid) = Uuid::parse_str(&raw) else {
                return invalid_uuid(&raw);
            };
            if fid == leader_uuid {
                continue;
            }
            if self.repo.get_instance(fid).is_err() {
                return DaemonResponse::Error {
                    code: "not_found".into(),
                    message: format!("follower instance '{raw}' not found"),
                };
            }
            if !followers.contains(&fid) {
                followers.push(fid);
            }
        }

        let session = SyncSessionConfig {
            active: args.active && !followers.is_empty(),
            leader_id: leader_uuid,
            follower_ids: followers,
            jitter_ms: args.jitter_ms.min(250),
            mirror_keyboard: args.mirror_keyboard,
            mirror_touch: args.mirror_touch,
            excluded_packages: args.excluded_packages,
        };
        let status = sync_to_proto(Some(&session));
        *self.sync_session.lock().await = Some(session);
        DaemonResponse::SyncStatus { status }
    }

    async fn handle_stop_sync(&self) -> DaemonResponse {
        *self.sync_session.lock().await = None;
        DaemonResponse::SyncStatus {
            status: sync_to_proto(None),
        }
    }

    /// Mirrors leader multi-touch events proportionally across all synced follower instances.
    pub(crate) async fn mirror_touch_to_followers(
        &self,
        leader_id: Uuid,
        events: &[GuestTouchPoint],
    ) {
        let Some(sync) = self.sync_session.lock().await.clone() else {
            return;
        };
        if !sync.active || !sync.mirror_touch || sync.leader_id != leader_id {
            return;
        }
        if self.is_package_excluded_from_sync(leader_id, &sync).await {
            return;
        }
        let Ok(leader_cfg) = self.repo.get_instance(leader_id) else {
            return;
        };
        let seq = self.sync_sequence.fetch_add(1, Ordering::Relaxed);

        for &follower_id in &sync.follower_ids {
            let Ok(follower_cfg) = self.repo.get_instance(follower_id) else {
                continue;
            };
            let delay_ms = sync.jitter_delay_ms(follower_id, seq);
            if delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            }
            let scaled: Vec<GuestTouchPoint> = events
                .iter()
                .map(|pt| GuestTouchPoint {
                    slot: pt.slot,
                    tracking_id: pt.tracking_id,
                    x_px: scale_touch_coordinate(
                        pt.x_px,
                        leader_cfg.display.width,
                        follower_cfg.display.width,
                    ),
                    y_px: scale_touch_coordinate(
                        pt.y_px,
                        leader_cfg.display.height,
                        follower_cfg.display.height,
                    ),
                    action: pt.action,
                })
                .collect();
            let fid_str = follower_id.to_string();
            let _ = self
                .handle_simple_guest_rpc(
                    &fid_str,
                    GuestRequest::InjectTouchEvents { events: scaled },
                )
                .await;
        }
    }

    /// Mirrors leader key events to all synced follower instances.
    pub(crate) async fn mirror_key_to_followers(&self, leader_id: Uuid, keycode: u32) {
        let Some(sync) = self.sync_session.lock().await.clone() else {
            return;
        };
        if !sync.active || !sync.mirror_keyboard || sync.leader_id != leader_id {
            return;
        }
        if self.is_package_excluded_from_sync(leader_id, &sync).await {
            return;
        }
        let seq = self.sync_sequence.fetch_add(1, Ordering::Relaxed);
        for &follower_id in &sync.follower_ids {
            let delay_ms = sync.jitter_delay_ms(follower_id, seq);
            if delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            }
            let fid_str = follower_id.to_string();
            let _ = self
                .handle_simple_guest_rpc(&fid_str, GuestRequest::InjectKeyEvent { keycode })
                .await;
        }
    }

    async fn is_package_excluded_from_sync(
        &self,
        instance_id: Uuid,
        sync: &SyncSessionConfig,
    ) -> bool {
        if sync.excluded_packages.is_empty() {
            return false;
        }
        let fg = self.foreground_packages.lock().await;
        fg.get(&instance_id)
            .is_some_and(|pkg| sync.excluded_packages.iter().any(|ex| ex == pkg))
    }

    async fn handle_create_snapshot(
        &self,
        instance_id: &str,
        name: &str,
        description: String,
    ) -> DaemonResponse {
        let Ok(uuid) = Uuid::parse_str(instance_id) else {
            return invalid_uuid(instance_id);
        };
        if self.repo.get_instance(uuid).is_err() {
            return DaemonResponse::Error {
                code: "not_found".into(),
                message: format!("instance '{instance_id}' not found"),
            };
        }
        if self
            .hypervisor
            .state(uuid)
            .await
            .unwrap_or(InstanceState::Stopped)
            != InstanceState::Stopped
        {
            return DaemonResponse::Error {
                code: "instance_running".into(),
                message: "stop the instance before creating a userdata snapshot".into(),
            };
        }

        let userdata_disk = self.paths.instance_dir(uuid).join("userdata.qcow2");
        let snaps_dir = self.paths.instance_snapshots_dir(uuid);
        match create_snapshot(&snaps_dir, &userdata_disk, name, description).await {
            Ok(info) => DaemonResponse::SnapshotCreated {
                snapshot: SnapshotSummary {
                    name: info.name,
                    created_at: info.created_at.to_rfc3339(),
                    size_bytes: info.size_bytes,
                    description: info.description,
                },
            },
            Err(err) => DaemonResponse::Error {
                code: "snapshot_failed".into(),
                message: err.to_string(),
            },
        }
    }

    async fn handle_list_snapshots(&self, instance_id: &str) -> DaemonResponse {
        let Ok(uuid) = Uuid::parse_str(instance_id) else {
            return invalid_uuid(instance_id);
        };
        let snaps_dir = self.paths.instance_snapshots_dir(uuid);
        match list_snapshots(&snaps_dir).await {
            Ok(items) => DaemonResponse::Snapshots {
                items: items
                    .into_iter()
                    .map(|s| SnapshotSummary {
                        name: s.name,
                        created_at: s.created_at.to_rfc3339(),
                        size_bytes: s.size_bytes,
                        description: s.description,
                    })
                    .collect(),
            },
            Err(err) => DaemonResponse::Error {
                code: "snapshot_list_failed".into(),
                message: err.to_string(),
            },
        }
    }

    async fn handle_restore_snapshot(&self, instance_id: &str, name: &str) -> DaemonResponse {
        let Ok(uuid) = Uuid::parse_str(instance_id) else {
            return invalid_uuid(instance_id);
        };
        if self
            .hypervisor
            .state(uuid)
            .await
            .unwrap_or(InstanceState::Stopped)
            != InstanceState::Stopped
        {
            return DaemonResponse::Error {
                code: "instance_running".into(),
                message: "stop the instance before restoring a userdata snapshot".into(),
            };
        }
        let userdata_disk = self.paths.instance_dir(uuid).join("userdata.qcow2");
        let snaps_dir = self.paths.instance_snapshots_dir(uuid);
        match restore_snapshot(&snaps_dir, &userdata_disk, name).await {
            Ok(_) => DaemonResponse::Ok,
            Err(err) => DaemonResponse::Error {
                code: "snapshot_restore_failed".into(),
                message: err.to_string(),
            },
        }
    }

    async fn handle_delete_snapshot(&self, instance_id: &str, name: &str) -> DaemonResponse {
        let Ok(uuid) = Uuid::parse_str(instance_id) else {
            return invalid_uuid(instance_id);
        };
        let snaps_dir = self.paths.instance_snapshots_dir(uuid);
        match delete_snapshot(&snaps_dir, name).await {
            Ok(()) => DaemonResponse::Ok,
            Err(err) => DaemonResponse::Error {
                code: "snapshot_delete_failed".into(),
                message: err.to_string(),
            },
        }
    }

    async fn handle_simulate_location(
        &self,
        instance_id: &str,
        latitude_e6: i32,
        longitude_e6: i32,
        altitude_m: i32,
    ) -> DaemonResponse {
        let Ok(uuid) = Uuid::parse_str(instance_id) else {
            return invalid_uuid(instance_id);
        };
        let mut cfg = match self.repo.get_instance(uuid) {
            Ok(c) => c,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "not_found".into(),
                    message: err.to_string(),
                };
            }
        };
        let loc = GeoLocation {
            latitude_e6: latitude_e6.clamp(-90_000_000, 90_000_000),
            longitude_e6: longitude_e6.clamp(-180_000_000, 180_000_000),
            altitude_m: altitude_m.clamp(-1_000, 100_000),
        };
        cfg.sensors.location = Some(loc);
        if let Err(err) = self.repo.save_instance(&cfg) {
            return DaemonResponse::Error {
                code: "storage_error".into(),
                message: err.to_string(),
            };
        }
        if let Ok((mut client, _)) = self.connect_guest(instance_id).await {
            let _ = client
                .call(GuestRequest::SimulateLocation {
                    latitude: loc.latitude_deg(),
                    longitude: loc.longitude_deg(),
                    altitude_m: loc.altitude_f64(),
                })
                .await;
        }
        DaemonResponse::Ok
    }

    async fn handle_simulate_battery(
        &self,
        instance_id: &str,
        level_percent: u8,
        charging: bool,
    ) -> DaemonResponse {
        let Ok(uuid) = Uuid::parse_str(instance_id) else {
            return invalid_uuid(instance_id);
        };
        let mut cfg = match self.repo.get_instance(uuid) {
            Ok(c) => c,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "not_found".into(),
                    message: err.to_string(),
                };
            }
        };
        cfg.sensors.battery_percent = level_percent.min(100);
        cfg.sensors.battery_charging = charging;
        if let Err(err) = self.repo.save_instance(&cfg) {
            return DaemonResponse::Error {
                code: "storage_error".into(),
                message: err.to_string(),
            };
        }
        if let Ok((mut client, _)) = self.connect_guest(instance_id).await {
            let _ = client
                .call(GuestRequest::SimulateBattery {
                    level_percent: cfg.sensors.battery_percent,
                    charging,
                })
                .await;
        }
        DaemonResponse::Ok
    }

    async fn handle_set_airplane_mode(&self, instance_id: &str, enabled: bool) -> DaemonResponse {
        let Ok(uuid) = Uuid::parse_str(instance_id) else {
            return invalid_uuid(instance_id);
        };
        let mut cfg = match self.repo.get_instance(uuid) {
            Ok(c) => c,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "not_found".into(),
                    message: err.to_string(),
                };
            }
        };
        cfg.sensors.airplane_mode = enabled;
        if let Err(err) = self.repo.save_instance(&cfg) {
            return DaemonResponse::Error {
                code: "storage_error".into(),
                message: err.to_string(),
            };
        }
        if let Ok((mut client, _)) = self.connect_guest(instance_id).await {
            let _ = client.call(GuestRequest::SetAirplaneMode { enabled }).await;
        }
        DaemonResponse::Ok
    }

    async fn handle_open_single_app_window(
        &self,
        instance_id: &str,
        package_name: String,
        width: Option<u32>,
        height: Option<u32>,
        dpi: Option<u32>,
        pin_shortcut: bool,
    ) -> DaemonResponse {
        let (mut client, uuid) = match self.connect_guest(instance_id).await {
            Ok(pair) => pair,
            Err((code, message)) => return DaemonResponse::Error { code, message },
        };
        let cfg = self.repo.get_instance(uuid).ok();
        let req_w = width.unwrap_or_else(|| cfg.as_ref().map_or(1280, |c| c.display.width));
        let req_h = height.unwrap_or_else(|| cfg.as_ref().map_or(720, |c| c.display.height));
        let req_dpi = dpi.unwrap_or_else(|| cfg.as_ref().map_or(240, |c| c.display.dpi));

        match client
            .call(GuestRequest::OpenVirtualDisplayApp {
                package_name: package_name.clone(),
                width: req_w,
                height: req_h,
                dpi: req_dpi,
            })
            .await
        {
            Ok(GuestResponse::VirtualDisplayOpened { info }) => {
                let shortcut_path = if pin_shortcut && let Some(apps_dir) = &self.applications_dir {
                    let title = package_name
                        .rsplit('.')
                        .next()
                        .unwrap_or(&package_name)
                        .to_string();
                    write_app_shortcut(
                        apps_dir,
                        &AppShortcutSpec {
                            instance_id: uuid,
                            package_name: package_name.clone(),
                            title,
                            summary: Some("Standalone CosmoDroid Android Window".into()),
                            icon_path: None,
                            is_game: true,
                            single_window: true,
                        },
                    )
                    .ok()
                    .map(|p| p.display().to_string())
                } else {
                    None
                };
                let _ = self.events.send(DaemonEvent::ForegroundPackageChanged {
                    instance_id: uuid.to_string(),
                    package_name: info.package_name.clone(),
                });
                DaemonResponse::SingleAppWindow {
                    window: SingleAppWindowInfo {
                        instance_id: uuid.to_string(),
                        display_id: info.display_id,
                        package_name: info.package_name,
                        width: info.width,
                        height: info.height,
                        dpi: info.dpi,
                        shortcut_path,
                    },
                }
            }
            Ok(GuestResponse::Error { code, message }) => DaemonResponse::Error { code, message },
            Ok(_) => DaemonResponse::Error {
                code: "unexpected_reply".into(),
                message: "unexpected reply opening virtual display".into(),
            },
            Err(err) => DaemonResponse::Error {
                code: "guest_rpc_failed".into(),
                message: err.to_string(),
            },
        }
    }

    fn handle_compute_layout(
        &self,
        preset_raw: &str,
        screen_width: u32,
        screen_height: u32,
        group: Option<&str>,
    ) -> DaemonResponse {
        let Some(preset) = InstanceLayoutPreset::parse(preset_raw) else {
            return DaemonResponse::Error {
                code: "invalid_layout".into(),
                message: format!(
                    "unknown layout preset '{preset_raw}' (use 2x2|3x2|main_and_side|cascade)"
                ),
            };
        };
        let instances = match self.repo.list_instances() {
            Ok(list) => list,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "storage_error".into(),
                    message: err.to_string(),
                };
            }
        };
        let filtered: Vec<_> = instances
            .into_iter()
            .filter(|inst| group.is_none_or(|g| matches_group(inst.group.as_deref(), g)))
            .collect();
        let rects = preset.compute_window_rects(filtered.len(), screen_width, screen_height);
        let mapped = filtered
            .into_iter()
            .zip(rects)
            .map(|(inst, (x, y, width, height))| WindowRectInfo {
                instance_id: inst.id.to_string(),
                name: inst.name,
                x,
                y,
                width,
                height,
            })
            .collect();
        DaemonResponse::WindowLayout {
            preset: preset_raw.to_string(),
            rects: mapped,
        }
    }
}

fn apply_instance_patch(
    cfg: &mut cosmodroid_core::InstanceConfig,
    patch: InstancePatch,
) -> Result<(), (&'static str, String)> {
    if let Some(vcpus) = patch.vcpus {
        cfg.resources.vcpus = vcpus;
    }
    if let Some(mem) = patch.memory_mib {
        cfg.resources.memory_mib = mem;
    }
    if let Some(fps) = patch.fps_limit {
        cfg.fps_limit = fps;
    }
    if let Some(w) = patch.display_width {
        cfg.display.width = w;
    }
    if let Some(h) = patch.display_height {
        cfg.display.height = h;
    }
    if let Some(dpi) = patch.display_dpi {
        cfg.display.dpi = dpi;
    }
    if let Some(profile_id) = patch.device_profile_id {
        let Some(profile) = DeviceProfile::built_in_presets()
            .into_iter()
            .find(|p| p.id == profile_id)
        else {
            return Err((
                "unknown_profile",
                format!("unknown device profile '{profile_id}'"),
            ));
        };
        cfg.device_profile = profile;
    }
    if let Some(gpu_str) = patch.gpu_backend {
        let Some(gpu) = GpuBackend::parse(&gpu_str) else {
            return Err(("invalid_gpu", format!("unknown GPU backend '{gpu_str}'")));
        };
        cfg.gpu_backend = gpu;
    }
    if let Some(hv_str) = patch.hypervisor {
        let Some(hv) = HypervisorKind::parse(&hv_str) else {
            return Err((
                "invalid_hypervisor",
                format!("unknown hypervisor '{hv_str}' (use qemu or crosvm)"),
            ));
        };
        cfg.hypervisor = hv;
    }
    match patch.group {
        GroupPatch::Unchanged => {}
        GroupPatch::Clear => cfg.group = None,
        GroupPatch::Set(g) => cfg.group = Some(g),
    }
    Ok(())
}

fn matches_group(instance_group: Option<&str>, filter: &str) -> bool {
    let f = filter.trim();
    if f.eq_ignore_ascii_case("all") || f == "*" {
        return true;
    }
    instance_group.is_some_and(|g| g.eq_ignore_ascii_case(f))
}

fn sync_to_proto(session: Option<&SyncSessionConfig>) -> SyncStatusInfo {
    match session {
        Some(s) => SyncStatusInfo {
            active: s.active,
            leader_id: Some(s.leader_id.to_string()),
            follower_ids: s.follower_ids.iter().map(Uuid::to_string).collect(),
            jitter_ms: s.jitter_ms,
            mirror_keyboard: s.mirror_keyboard,
            mirror_touch: s.mirror_touch,
            excluded_packages: s.excluded_packages.clone(),
        },
        None => SyncStatusInfo {
            active: false,
            leader_id: None,
            follower_ids: Vec::new(),
            jitter_ms: 0,
            mirror_keyboard: true,
            mirror_touch: true,
            excluded_packages: Vec::new(),
        },
    }
}
