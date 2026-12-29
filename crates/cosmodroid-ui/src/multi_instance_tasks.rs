//! Async daemon tasks and state transitions for the Phase 7 Multi-Instance Manager drawer.

use cosmic::prelude::*;
use cosmodroid_core::{
    ConfigRepository, EcoModePolicy, GeoLocation, HypervisorKind, InstanceLayoutPreset,
};
use cosmodroid_daemon::DaemonClient;
use cosmodroid_proto::{
    DaemonRequest, DaemonResponse, InstanceTelemetry, ResourceBudgetInfo, SnapshotSummary,
    SyncStatusInfo,
};
use uuid::Uuid;

use crate::app::{CosmoDroidApp, Message};

impl CosmoDroidApp {
    pub(crate) fn handle_multi_instance_message(
        &mut self,
        message: Message,
    ) -> Task<cosmic::Action<Message>> {
        match message {
            Message::RefreshTelemetry => return self.spawn_refresh_telemetry(),
            Message::TelemetryLoaded(res) => self.on_telemetry_loaded(res),
            Message::SwitchInstanceHypervisor(id, kind) => {
                return self.spawn_update_hypervisor(id, kind);
            }
            Message::AdjustInstanceResources(id, dvcpu, dram, fps) => {
                return self.spawn_adjust_resources(id, dvcpu, dram, fps);
            }
            Message::ToggleInstanceEcoMode(id, enabled, policy) => {
                return self.spawn_toggle_eco_mode(id, enabled, policy);
            }
            Message::SetAllInstancesEcoMode(enabled) => {
                return self.spawn_set_all_eco_mode(enabled);
            }
            Message::AssignInstanceGroup(id, group) => {
                return self.spawn_assign_group(id, group);
            }
            Message::ToggleSyncFollower(id) => {
                if let Some(pos) = self
                    .state
                    .multi
                    .sync_selected_followers
                    .iter()
                    .position(|f| *f == id)
                {
                    self.state.multi.sync_selected_followers.remove(pos);
                } else {
                    self.state.multi.sync_selected_followers.push(id);
                }
            }
            Message::SetSyncJitter(ms) => self.state.multi.sync_jitter_ms = ms.min(250),
            Message::StartMultiSync => return self.spawn_start_sync(),
            Message::StopMultiSync => return self.spawn_stop_sync(),
            Message::SyncStatusLoaded(res) => self.on_sync_status_loaded(res),
            Message::SnapshotNameChanged(v) => self.state.multi.snapshot_name_draft = v,
            Message::CreateInstanceSnapshot => return self.spawn_create_snapshot(),
            Message::RefreshSnapshots => return self.spawn_refresh_snapshots(),
            Message::RestoreInstanceSnapshot(name) => return self.spawn_restore_snapshot(name),
            Message::DeleteInstanceSnapshot(name) => return self.spawn_delete_snapshot(name),
            Message::SnapshotsLoaded(res) => self.on_snapshots_loaded(res),
            Message::ApplyGpsPreset(slug) => return self.spawn_gps_preset(slug),
            Message::SetSimulatedBattery(pct, charging) => {
                return self.spawn_simulate_battery(pct, charging);
            }
            Message::ToggleAirplaneMode => return self.spawn_toggle_airplane_mode(),
            Message::SingleAppPkgChanged(v) => self.state.multi.single_app_pkg_draft = v,
            Message::LaunchSingleAppWindow => return self.spawn_single_app_window(),
            Message::PreviewLayoutPreset(preset) => self.on_preview_layout_preset(preset),
            _ => {}
        }
        Task::none()
    }

    fn spawn_refresh_telemetry(&self) -> Task<cosmic::Action<Message>> {
        let sock = self.paths.daemon_socket();
        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&sock, "cosmodroid-ui")
                    .await
                    .map_err(|e| e.to_string())?;
                match client
                    .call(DaemonRequest::GetTelemetry)
                    .await
                    .map_err(|e| e.to_string())?
                {
                    DaemonResponse::TelemetryReport { instances, budget } => {
                        Ok((instances, budget))
                    }
                    DaemonResponse::Error { message, .. } => Err(message),
                    _ => Err("beklenmeyen telemetri yanıtı".into()),
                }
            },
            |res| cosmic::Action::App(Message::TelemetryLoaded(res)),
        )
    }

    fn on_telemetry_loaded(
        &mut self,
        res: Result<(Vec<InstanceTelemetry>, ResourceBudgetInfo), String>,
    ) {
        match res {
            Ok((items, budget)) => {
                self.state.multi.telemetry = items;
                self.state.multi.budget = Some(budget);
            }
            Err(err) => {
                self.state.last_toast = Some(format!("Telemetri alınamadı: {err}"));
            }
        }
    }

    fn spawn_update_hypervisor(
        &mut self,
        id: Uuid,
        kind: HypervisorKind,
    ) -> Task<cosmic::Action<Message>> {
        let sock = self.paths.daemon_socket();
        let paths = self.paths.clone();
        Task::perform(
            async move {
                if let Ok(mut client) = DaemonClient::connect(&sock, "cosmodroid-ui").await {
                    match client
                        .call(DaemonRequest::UpdateInstanceConfig {
                            instance_id: id.to_string(),
                            vcpus: None,
                            memory_mib: None,
                            fps_limit: None,
                            display_width: None,
                            display_height: None,
                            display_dpi: None,
                            device_profile_id: None,
                            gpu_backend: None,
                            hypervisor: Some(kind.as_str().to_string()),
                            group: None,
                        })
                        .await
                    {
                        Ok(DaemonResponse::InstanceUpdated { summary }) => {
                            return Ok(format!(
                                "'{}' motoru '{}' olarak güncellendi.",
                                summary.name, summary.hypervisor
                            ));
                        }
                        Ok(DaemonResponse::Error { message, .. }) => return Err(message),
                        _ => {}
                    }
                }
                let repo = ConfigRepository::new(paths);
                let mut cfg = repo.get_instance(id).map_err(|e| e.to_string())?;
                cfg.hypervisor = kind;
                repo.save_instance(&cfg).map_err(|e| e.to_string())?;
                Ok(format!(
                    "'{}' motoru '{}' olarak kaydedildi.",
                    cfg.name,
                    kind.as_str()
                ))
            },
            |res| cosmic::Action::App(Message::InstancesReloaded(res)),
        )
    }

    fn spawn_adjust_resources(
        &mut self,
        id: Uuid,
        dvcpu: u32,
        dram: u32,
        fps_limit: Option<u32>,
    ) -> Task<cosmic::Action<Message>> {
        let paths = self.paths.clone();
        Task::perform(
            async move {
                let repo = ConfigRepository::new(paths);
                let mut cfg = repo.get_instance(id).map_err(|e| e.to_string())?;
                cfg.resources.vcpus = cfg.resources.vcpus.saturating_add(dvcpu).min(16);
                cfg.resources.memory_mib =
                    cfg.resources.memory_mib.saturating_add(dram).min(32_768);
                if let Some(fps) = fps_limit {
                    cfg.fps_limit = fps.clamp(5, 240);
                }
                repo.save_instance(&cfg).map_err(|e| e.to_string())?;
                Ok(format!(
                    "'{}' güncellendi ({} vCPU, {} MiB, {} FPS).",
                    cfg.name, cfg.resources.vcpus, cfg.resources.memory_mib, cfg.fps_limit
                ))
            },
            |res| cosmic::Action::App(Message::InstancesReloaded(res)),
        )
    }

    fn spawn_toggle_eco_mode(
        &mut self,
        id: Uuid,
        enabled: bool,
        policy: EcoModePolicy,
    ) -> Task<cosmic::Action<Message>> {
        let sock = self.paths.daemon_socket();
        let paths = self.paths.clone();
        Task::perform(
            async move {
                if let Ok(mut client) = DaemonClient::connect(&sock, "cosmodroid-ui").await
                    && let Ok(DaemonResponse::InstanceUpdated { summary }) = client
                        .call(DaemonRequest::SetEcoMode {
                            instance_id: id.to_string(),
                            enabled,
                            target_fps: Some(10),
                            mute_audio: Some(true),
                            policy: Some(policy.as_str().to_string()),
                        })
                        .await
                {
                    return Ok(format!(
                        "'{}' için Eco-Mode {}.",
                        summary.name,
                        if enabled { "açıldı" } else { "kapatıldı" }
                    ));
                }
                let repo = ConfigRepository::new(paths);
                let mut cfg = repo.get_instance(id).map_err(|e| e.to_string())?;
                cfg.eco_mode.enabled = enabled;
                cfg.eco_mode.policy = policy;
                cfg.eco_mode = cfg.eco_mode.normalized();
                repo.save_instance(&cfg).map_err(|e| e.to_string())?;
                Ok(format!(
                    "'{}' için Eco-Mode {}.",
                    cfg.name,
                    if enabled { "açıldı" } else { "kapatıldı" }
                ))
            },
            |res| cosmic::Action::App(Message::InstancesReloaded(res)),
        )
    }

    fn spawn_set_all_eco_mode(&self, enabled: bool) -> Task<cosmic::Action<Message>> {
        let sock = self.paths.daemon_socket();
        let paths = self.paths.clone();
        Task::perform(
            async move {
                if let Ok(mut client) = DaemonClient::connect(&sock, "cosmodroid-ui").await
                    && let Ok(DaemonResponse::BatchResult { succeeded, .. }) = client
                        .call(DaemonRequest::SetAllEcoMode {
                            enabled,
                            group: None,
                            target_fps: Some(10),
                        })
                        .await
                {
                    return Ok(format!(
                        "{} örnek için Eco-Mode {}.",
                        succeeded.len(),
                        if enabled { "açıldı" } else { "kapatıldı" }
                    ));
                }
                let repo = ConfigRepository::new(paths);
                let list = repo.list_instances().map_err(|e| e.to_string())?;
                for mut cfg in list {
                    cfg.eco_mode.enabled = enabled;
                    repo.save_instance(&cfg).map_err(|e| e.to_string())?;
                }
                Ok(format!(
                    "Tüm örnekler için Eco-Mode {}.",
                    if enabled { "açıldı" } else { "kapatıldı" }
                ))
            },
            |res| cosmic::Action::App(Message::InstancesReloaded(res)),
        )
    }

    fn spawn_assign_group(&self, id: Uuid, group: Option<String>) -> Task<cosmic::Action<Message>> {
        let paths = self.paths.clone();
        Task::perform(
            async move {
                let repo = ConfigRepository::new(paths);
                let mut cfg = repo.get_instance(id).map_err(|e| e.to_string())?;
                cfg.group.clone_from(&group);
                repo.save_instance(&cfg).map_err(|e| e.to_string())?;
                Ok(format!(
                    "'{}' grubu '{}' olarak ayarlandı.",
                    cfg.name,
                    group.as_deref().unwrap_or("Yok")
                ))
            },
            |res| cosmic::Action::App(Message::InstancesReloaded(res)),
        )
    }

    fn spawn_start_sync(&mut self) -> Task<cosmic::Action<Message>> {
        let Some(leader) = self.state.viewport.active_instance_id else {
            self.state.last_toast = Some("Önce lider Android örneğini seçin.".into());
            return Task::none();
        };
        let followers: Vec<String> = self
            .state
            .multi
            .sync_selected_followers
            .iter()
            .filter(|&&f| f != leader)
            .map(Uuid::to_string)
            .collect();
        if followers.is_empty() {
            self.state.last_toast = Some("En az bir takipçi örnek seçin.".into());
            return Task::none();
        }
        let jitter_ms = self.state.multi.sync_jitter_ms;
        let sock = self.paths.daemon_socket();
        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&sock, "cosmodroid-ui")
                    .await
                    .map_err(|e| e.to_string())?;
                match client
                    .call(DaemonRequest::ConfigureSync {
                        active: true,
                        leader_id: leader.to_string(),
                        follower_ids: followers,
                        jitter_ms,
                        mirror_keyboard: true,
                        mirror_touch: true,
                        excluded_packages: Vec::new(),
                    })
                    .await
                    .map_err(|e| e.to_string())?
                {
                    DaemonResponse::SyncStatus { status } => Ok(status),
                    DaemonResponse::Error { message, .. } => Err(message),
                    _ => Err("beklenmeyen sync yanıtı".into()),
                }
            },
            |res| cosmic::Action::App(Message::SyncStatusLoaded(res)),
        )
    }

    fn spawn_stop_sync(&self) -> Task<cosmic::Action<Message>> {
        let sock = self.paths.daemon_socket();
        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&sock, "cosmodroid-ui")
                    .await
                    .map_err(|e| e.to_string())?;
                match client
                    .call(DaemonRequest::StopSync)
                    .await
                    .map_err(|e| e.to_string())?
                {
                    DaemonResponse::SyncStatus { status } => Ok(status),
                    DaemonResponse::Error { message, .. } => Err(message),
                    _ => Err("beklenmeyen sync yanıtı".into()),
                }
            },
            |res| cosmic::Action::App(Message::SyncStatusLoaded(res)),
        )
    }

    fn on_sync_status_loaded(&mut self, res: Result<SyncStatusInfo, String>) {
        match res {
            Ok(status) => {
                let msg = if status.active {
                    format!(
                        "Multi-Instance Sync etkin ({} takipçi, {} ms jitter).",
                        status.follower_ids.len(),
                        status.jitter_ms
                    )
                } else {
                    "Multi-Instance Sync durduruldu.".into()
                };
                self.state.multi.sync_status = status;
                self.state.last_toast = Some(msg);
            }
            Err(err) => {
                self.state.last_toast = Some(format!("Sync işlemi başarısız: {err}"));
            }
        }
    }

    fn spawn_create_snapshot(&mut self) -> Task<cosmic::Action<Message>> {
        let Some(id) = self.state.viewport.active_instance_id else {
            self.state.last_toast = Some("Önce bir örnek seçin.".into());
            return Task::none();
        };
        let name = self.state.multi.snapshot_name_draft.trim().to_string();
        if name.is_empty() {
            self.state.last_toast = Some("Snapshot adı girin (ör. before-patch).".into());
            return Task::none();
        }
        let sock = self.paths.daemon_socket();
        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&sock, "cosmodroid-ui")
                    .await
                    .map_err(|e| e.to_string())?;
                match client
                    .call(DaemonRequest::CreateSnapshot {
                        instance_id: id.to_string(),
                        name: name.clone(),
                        description: "COSMIC UI snapshot".into(),
                    })
                    .await
                    .map_err(|e| e.to_string())?
                {
                    DaemonResponse::SnapshotCreated { .. } => {
                        fetch_snapshots_via_client(&mut client, id).await
                    }
                    DaemonResponse::Error { message, .. } => Err(message),
                    _ => Err("snapshot yanıtı beklenmiyordu".into()),
                }
            },
            |res| cosmic::Action::App(Message::SnapshotsLoaded(res)),
        )
    }

    fn spawn_refresh_snapshots(&self) -> Task<cosmic::Action<Message>> {
        let Some(id) = self.state.viewport.active_instance_id else {
            return Task::none();
        };
        let sock = self.paths.daemon_socket();
        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&sock, "cosmodroid-ui")
                    .await
                    .map_err(|e| e.to_string())?;
                fetch_snapshots_via_client(&mut client, id).await
            },
            |res| cosmic::Action::App(Message::SnapshotsLoaded(res)),
        )
    }

    fn spawn_restore_snapshot(&self, name: String) -> Task<cosmic::Action<Message>> {
        let Some(id) = self.state.viewport.active_instance_id else {
            return Task::none();
        };
        let sock = self.paths.daemon_socket();
        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&sock, "cosmodroid-ui")
                    .await
                    .map_err(|e| e.to_string())?;
                match client
                    .call(DaemonRequest::RestoreSnapshot {
                        instance_id: id.to_string(),
                        name: name.clone(),
                    })
                    .await
                    .map_err(|e| e.to_string())?
                {
                    DaemonResponse::Ok => Ok(format!("'{name}' anlık görüntüsü geri yüklendi.")),
                    DaemonResponse::Error { message, .. } => Err(message),
                    _ => Err("beklenmeyen snapshot geri yükleme yanıtı".into()),
                }
            },
            |res| cosmic::Action::App(Message::InstancesReloaded(res)),
        )
    }

    fn spawn_delete_snapshot(&self, name: String) -> Task<cosmic::Action<Message>> {
        let Some(id) = self.state.viewport.active_instance_id else {
            return Task::none();
        };
        let sock = self.paths.daemon_socket();
        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&sock, "cosmodroid-ui")
                    .await
                    .map_err(|e| e.to_string())?;
                match client
                    .call(DaemonRequest::DeleteSnapshot {
                        instance_id: id.to_string(),
                        name,
                    })
                    .await
                    .map_err(|e| e.to_string())?
                {
                    DaemonResponse::Ok => fetch_snapshots_via_client(&mut client, id).await,
                    DaemonResponse::Error { message, .. } => Err(message),
                    _ => Err("beklenmeyen snapshot silme yanıtı".into()),
                }
            },
            |res| cosmic::Action::App(Message::SnapshotsLoaded(res)),
        )
    }

    fn on_snapshots_loaded(&mut self, res: Result<Vec<SnapshotSummary>, String>) {
        match res {
            Ok(items) => {
                let count = items.len();
                self.state.multi.snapshots = items;
                self.state.multi.snapshot_name_draft.clear();
                self.state.last_toast = Some(format!("Snapshot listesi güncellendi ({count})."));
            }
            Err(err) => {
                self.state.last_toast = Some(format!("Snapshot hatası: {err}"));
            }
        }
    }

    fn spawn_gps_preset(&mut self, slug: &'static str) -> Task<cosmic::Action<Message>> {
        let Some(id) = self.state.viewport.active_instance_id else {
            self.state.last_toast = Some("Önce bir örnek seçin.".into());
            return Task::none();
        };
        let Some(loc) = GeoLocation::preset_by_name(slug) else {
            return Task::none();
        };
        let sock = self.paths.daemon_socket();
        let paths = self.paths.clone();
        Task::perform(
            async move {
                if let Ok(mut client) = DaemonClient::connect(&sock, "cosmodroid-ui").await {
                    let _ = client
                        .call(DaemonRequest::SimulateLocation {
                            instance_id: id.to_string(),
                            latitude_e6: loc.latitude_e6,
                            longitude_e6: loc.longitude_e6,
                            altitude_m: loc.altitude_m,
                        })
                        .await;
                } else {
                    let repo = ConfigRepository::new(paths);
                    let mut cfg = repo.get_instance(id).map_err(|e| e.to_string())?;
                    cfg.sensors.location = Some(loc);
                    repo.save_instance(&cfg).map_err(|e| e.to_string())?;
                }
                Ok(format!(
                    "GPS konumu '{slug}' ({:.4}, {:.4}) olarak ayarlandı.",
                    loc.latitude_deg(),
                    loc.longitude_deg()
                ))
            },
            |res| cosmic::Action::App(Message::InstancesReloaded(res)),
        )
    }

    fn spawn_simulate_battery(
        &mut self,
        level_percent: u8,
        charging: bool,
    ) -> Task<cosmic::Action<Message>> {
        let Some(id) = self.state.viewport.active_instance_id else {
            return Task::none();
        };
        let sock = self.paths.daemon_socket();
        let paths = self.paths.clone();
        Task::perform(
            async move {
                if let Ok(mut client) = DaemonClient::connect(&sock, "cosmodroid-ui").await {
                    let _ = client
                        .call(DaemonRequest::SimulateBattery {
                            instance_id: id.to_string(),
                            level_percent,
                            charging,
                        })
                        .await;
                } else {
                    let repo = ConfigRepository::new(paths);
                    let mut cfg = repo.get_instance(id).map_err(|e| e.to_string())?;
                    cfg.sensors.battery_percent = level_percent;
                    cfg.sensors.battery_charging = charging;
                    repo.save_instance(&cfg).map_err(|e| e.to_string())?;
                }
                Ok(format!(
                    "Pil simülasyonu: %{level_percent} ({}).",
                    if charging { "Şarjda" } else { "Pilde" }
                ))
            },
            |res| cosmic::Action::App(Message::InstancesReloaded(res)),
        )
    }

    fn spawn_toggle_airplane_mode(&mut self) -> Task<cosmic::Action<Message>> {
        let Some(id) = self.state.viewport.active_instance_id else {
            return Task::none();
        };
        let next_enabled = self
            .state
            .instances
            .iter()
            .find(|i| i.id == id)
            .is_some_and(|i| !i.sensors.airplane_mode);
        let sock = self.paths.daemon_socket();
        let paths = self.paths.clone();
        Task::perform(
            async move {
                if let Ok(mut client) = DaemonClient::connect(&sock, "cosmodroid-ui").await {
                    let _ = client
                        .call(DaemonRequest::SetAirplaneMode {
                            instance_id: id.to_string(),
                            enabled: next_enabled,
                        })
                        .await;
                } else {
                    let repo = ConfigRepository::new(paths);
                    let mut cfg = repo.get_instance(id).map_err(|e| e.to_string())?;
                    cfg.sensors.airplane_mode = next_enabled;
                    repo.save_instance(&cfg).map_err(|e| e.to_string())?;
                }
                Ok(format!(
                    "Uçak modu {}.",
                    if next_enabled {
                        "açıldı"
                    } else {
                        "kapatıldı"
                    }
                ))
            },
            |res| cosmic::Action::App(Message::InstancesReloaded(res)),
        )
    }

    fn spawn_single_app_window(&mut self) -> Task<cosmic::Action<Message>> {
        let Some(id) = self.state.viewport.active_instance_id else {
            self.state.last_toast = Some("Önce bir Android örneği seçin.".into());
            return Task::none();
        };
        let pkg = self.state.multi.single_app_pkg_draft.trim().to_string();
        if pkg.is_empty() {
            self.state.last_toast = Some("Paket adı girin (ör. org.fdroid.fdroid).".into());
            return Task::none();
        }
        let sock = self.paths.daemon_socket();
        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&sock, "cosmodroid-ui")
                    .await
                    .map_err(|e| e.to_string())?;
                match client
                    .call(DaemonRequest::OpenSingleAppWindow {
                        instance_id: id.to_string(),
                        package_name: pkg,
                        width: Some(1280),
                        height: Some(720),
                        dpi: Some(240),
                        pin_shortcut: true,
                    })
                    .await
                    .map_err(|e| e.to_string())?
                {
                    DaemonResponse::SingleAppWindow { window } => Ok(format!(
                        "Tek Pencere (#{}): {} ({}x{}) — COSMIC Dock kısayolu hazır.",
                        window.display_id, window.package_name, window.width, window.height
                    )),
                    DaemonResponse::Error { message, .. } => Err(message),
                    _ => Err("beklenmeyen tek pencere yanıtı".into()),
                }
            },
            |res| cosmic::Action::App(Message::InstancesReloaded(res)),
        )
    }

    fn on_preview_layout_preset(&mut self, raw: &str) {
        let Some(preset) = InstanceLayoutPreset::parse(raw) else {
            return;
        };
        let rects = preset.compute_window_rects(self.state.instances.len(), 1920, 1080);
        if rects.is_empty() {
            self.state.multi.layout_preview_text = Some("Yerleştirilecek örnek bulunamadı.".into());
            return;
        }
        let summary: Vec<String> = self
            .state
            .instances
            .iter()
            .zip(rects)
            .map(|(inst, (x, y, w, h))| format!("{}: ({x},{y}) {w}x{h}", inst.name))
            .collect();
        self.state.multi.layout_preview_text = Some(summary.join(" | "));
    }
}

async fn fetch_snapshots_via_client(
    client: &mut DaemonClient,
    id: Uuid,
) -> Result<Vec<SnapshotSummary>, String> {
    match client
        .call(DaemonRequest::ListSnapshots {
            instance_id: id.to_string(),
        })
        .await
        .map_err(|e| e.to_string())?
    {
        DaemonResponse::Snapshots { items } => Ok(items),
        DaemonResponse::Error { message, .. } => Err(message),
        _ => Err("beklenmeyen snapshot listesi yanıtı".into()),
    }
}
