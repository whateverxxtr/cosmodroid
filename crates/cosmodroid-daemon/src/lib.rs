//! Background VM lifecycle, image download, and IPC orchestrator for `CosmoDroid`.

pub(crate) mod adb_bridge;
pub mod client;
pub mod guest_client;
mod guest_ops;
mod input_ops;
pub mod media_hw;
mod multi_instance_ops;
pub mod notifications;
mod overlay_ops;
mod release_ops;
mod stage3_ops;
mod store_ops;
pub mod tray;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Instant;

use cosmodroid_core::{
    ConfigRepository, CosmoDroidPaths, DeviceProfile, HypervisorKind, InstanceConfig,
    InstanceState, SyncSessionConfig,
};
use cosmodroid_doctor::{HostReport, run_diagnostics};
use cosmodroid_hypervisor::{
    HypervisorBackend, LaunchArtifacts, MultiHypervisorBackend, OverlayMount, ensure_userdata_disk,
    resolve_gpu_backend,
};
use cosmodroid_image::{DownloadProgress, HttpImageManager, ImageManager, OverlayManager};
use cosmodroid_input::{KeymapRepository, KeymapperEngine};
use cosmodroid_proto::{
    DAEMON_PROTOCOL_VERSION, DaemonEnvelope, DaemonEvent, DaemonPayload, DaemonRequest,
    DaemonResponse, GuestRequest, InstanceSummary, ProtoError, read_typed_frame, write_typed_frame,
};
use cosmodroid_store::{
    CompatibilityDatabase, GooglePlayConfig, IconCache, PlayAuthStore, StoreAggregator,
};
use thiserror::Error;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Mutex, broadcast, mpsc, watch};
use tracing::{debug, info, warn};
use uuid::Uuid;

pub use adb_bridge::is_android_launcher_package;
pub use client::{ClientError, DaemonClient};
pub use guest_client::{GuestClient, GuestClientError, GuestEndpoint};

/// Errors produced while starting or running the daemon socket server.
#[derive(Debug, Error)]
pub enum DaemonError {
    #[error("daemon I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("core config error: {0}")]
    Core(#[from] cosmodroid_core::CoreError),

    #[error("image manager initialization error: {0}")]
    Image(#[from] cosmodroid_image::ImageError),

    #[error("store engine initialization error: {0}")]
    Store(#[from] cosmodroid_store::StoreError),
}

/// Core orchestrator state shared across concurrent UI/CLI Unix-socket client sessions.
pub struct Orchestrator {
    paths: CosmoDroidPaths,
    repo: ConfigRepository,
    hypervisor: Arc<dyn HypervisorBackend>,
    images: HttpImageManager,
    overlays: OverlayManager,
    keymaps: KeymapRepository,
    input_engines: Mutex<HashMap<Uuid, KeymapperEngine>>,
    sync_session: Mutex<Option<SyncSessionConfig>>,
    sync_sequence: AtomicU64,
    foreground_packages: Arc<Mutex<HashMap<Uuid, String>>>,
    foreground_probe_in_flight: Arc<Mutex<HashSet<Uuid>>>,
    seen_notifications: Arc<Mutex<HashMap<Uuid, HashSet<String>>>>,
    notif_probe_in_flight: Arc<Mutex<HashSet<Uuid>>>,
    notif_last_poll: Arc<Mutex<HashMap<Uuid, Instant>>>,
    notification_targets: Arc<Mutex<HashMap<u32, (Uuid, String)>>>,
    tray: tray::TrayHandle,
    prev_cpu_samples: Mutex<HashMap<Uuid, (u64, Instant)>>,
    boot_ready_instances: Arc<Mutex<HashSet<Uuid>>>,
    boot_probe_in_flight: Arc<Mutex<HashSet<Uuid>>>,
    store: StoreAggregator,
    icons: IconCache,
    auth_store: PlayAuthStore,
    applications_dir: Option<PathBuf>,
    host_report: HostReport,
    started_at: Instant,
    events: broadcast::Sender<DaemonEvent>,
}

impl Orchestrator {
    /// Builds a production [`Orchestrator`] using [`MultiHypervisorBackend`] (`QEMU` + `crosvm`),
    /// [`HttpImageManager`], [`OverlayManager`], [`KeymapRepository`], [`StoreAggregator`],
    /// [`IconCache`], [`PlayAuthStore`], and live host hardware diagnostics.
    pub fn new(paths: CosmoDroidPaths) -> Result<Self, DaemonError> {
        paths.ensure_all()?;
        let repo = ConfigRepository::new(paths.clone());
        let global = repo.load_global_config().unwrap_or_default();
        let enable_tray = global.enable_system_tray;
        let images = HttpImageManager::new(paths.clone())?;
        let auth_store = PlayAuthStore::in_config_dir(&paths.config_dir);
        let saved_session = auth_store.load().ok().flatten();
        let compat = CompatibilityDatabase::load_from_config_dir(&paths.config_dir);
        let play_cfg = GooglePlayConfig {
            locale: global.store_locale,
            country: global.store_country,
            dispenser_url: global.play_dispenser_url,
            ..GooglePlayConfig::default()
        };
        let store = StoreAggregator::with_play_config(
            play_cfg,
            saved_session,
            compat,
            Some(paths.store_cache_dir()),
        )?;
        let host_report = run_diagnostics();
        let mut orch = Self::with_components(
            paths,
            repo,
            Arc::new(MultiHypervisorBackend::default()),
            images,
            host_report,
        )
        .with_store(store);
        orch.tray = tray::TrayHandle::spawn_if_enabled(enable_tray);
        notifications::spawn_notification_action_listener(
            Arc::clone(&orch.notification_targets),
            orch.events.clone(),
        );
        Ok(orch)
    }

    /// Constructs an [`Orchestrator`] with injected dependencies (useful for testing or
    /// swapping hypervisor backends such as `crosvm`).
    pub fn with_components(
        paths: CosmoDroidPaths,
        repo: ConfigRepository,
        hypervisor: Arc<dyn HypervisorBackend>,
        images: HttpImageManager,
        host_report: HostReport,
    ) -> Self {
        let (events, _) = broadcast::channel(128);
        let overlays = OverlayManager::new(paths.clone()).expect("overlay manager initializes");
        let keymaps = KeymapRepository::new(paths.clone());
        let store = StoreAggregator::new(Vec::new(), Some(paths.store_cache_dir()))
            .expect("empty store aggregator initializes cleanly");
        let icons = IconCache::in_store_cache(&paths.store_cache_dir())
            .expect("icon cache HTTP client initializes cleanly");
        let auth_store = PlayAuthStore::in_config_dir(&paths.config_dir);
        Self {
            paths,
            repo,
            hypervisor,
            images,
            overlays,
            keymaps,
            input_engines: Mutex::new(HashMap::new()),
            sync_session: Mutex::new(None),
            sync_sequence: AtomicU64::new(0),
            foreground_packages: Arc::new(Mutex::new(HashMap::new())),
            foreground_probe_in_flight: Arc::new(Mutex::new(HashSet::new())),
            seen_notifications: Arc::new(Mutex::new(HashMap::new())),
            notif_probe_in_flight: Arc::new(Mutex::new(HashSet::new())),
            notif_last_poll: Arc::new(Mutex::new(HashMap::new())),
            notification_targets: Arc::new(Mutex::new(HashMap::new())),
            tray: tray::TrayHandle::default(),
            prev_cpu_samples: Mutex::new(HashMap::new()),
            boot_ready_instances: Arc::new(Mutex::new(HashSet::new())),
            boot_probe_in_flight: Arc::new(Mutex::new(HashSet::new())),
            store,
            icons,
            auth_store,
            applications_dir: store_ops::default_applications_dir(),
            host_report,
            started_at: Instant::now(),
            events,
        }
    }

    /// Replaces the [`StoreAggregator`] used for remote app search and downloads.
    #[must_use]
    pub fn with_store(mut self, store: StoreAggregator) -> Self {
        self.store = store;
        self
    }

    /// Overrides the target directory for generated COSMIC `.desktop` app shortcuts.
    #[must_use]
    pub fn with_applications_dir(mut self, dir: Option<PathBuf>) -> Self {
        self.applications_dir = dir;
        self
    }

    /// Subscribes to live [`DaemonEvent`] broadcasts.
    pub fn subscribe_events(&self) -> broadcast::Receiver<DaemonEvent> {
        self.events.subscribe()
    }

    /// Dispatches a single [`DaemonRequest`] and returns its [`DaemonResponse`].
    pub async fn handle_request(&self, request: DaemonRequest) -> DaemonResponse {
        match request {
            DaemonRequest::Handshake {
                client_name,
                protocol_version,
            } => self.handle_handshake(&client_name, protocol_version),
            DaemonRequest::GetDaemonStatus => self.handle_status().await,
            DaemonRequest::ListInstances => self.handle_list_instances().await,
            DaemonRequest::CreateInstance {
                name,
                image_id,
                device_profile_id,
            } => self.handle_create_instance(name, image_id, &device_profile_id),
            DaemonRequest::CloneInstance {
                source_id,
                new_name,
            } => self.handle_clone_instance(&source_id, new_name).await,
            DaemonRequest::ResetInstance { instance_id } => {
                self.handle_reset_instance(&instance_id).await
            }
            DaemonRequest::SetInstanceOverlayDisabled {
                instance_id,
                overlay_id,
                disabled,
            } => self.handle_set_instance_overlay_disabled(&instance_id, &overlay_id, disabled),
            DaemonRequest::DeleteInstance { instance_id } => {
                self.handle_delete_instance(&instance_id).await
            }
            DaemonRequest::StartInstance { instance_id } => {
                self.handle_start_instance(&instance_id).await
            }
            DaemonRequest::StopInstance { instance_id } => {
                self.handle_stop_instance(&instance_id).await
            }
            DaemonRequest::PauseInstance { instance_id } => {
                self.handle_pause_instance(&instance_id).await
            }
            DaemonRequest::ResumeInstance { instance_id } => {
                self.handle_resume_instance(&instance_id).await
            }
            DaemonRequest::SubscribeEvents => DaemonResponse::Ok,
            other => self.handle_image_overlay_or_guest_request(other).await,
        }
    }

    async fn handle_image_overlay_or_guest_request(
        &self,
        request: DaemonRequest,
    ) -> DaemonResponse {
        match request {
            DaemonRequest::DownloadImage { image_id } => {
                self.handle_download_image(&image_id).await
            }
            DaemonRequest::CheckImageUpdates { channel } => {
                self.handle_check_image_updates(channel.as_deref()).await
            }
            DaemonRequest::RemoveImage { image_id } => self.handle_remove_image(&image_id),
            DaemonRequest::PruneImages => self.handle_prune_images(),
            DaemonRequest::ImportOfflineImage { bundle_dir } => {
                self.handle_import_offline_image(&bundle_dir).await
            }
            DaemonRequest::ExportOfflineImage {
                image_id,
                out_dir,
                compress_zstd,
            } => {
                self.handle_export_offline_image(&image_id, &out_dir, compress_zstd)
                    .await
            }
            DaemonRequest::ListOverlays => self.handle_list_overlays(),
            DaemonRequest::InstallOverlay {
                id,
                name,
                kind,
                version,
                description,
                source_path_or_url,
                expected_sha256,
                min_api,
                max_api,
            } => {
                self.handle_install_overlay(
                    id,
                    name,
                    kind,
                    version,
                    description,
                    source_path_or_url,
                    expected_sha256,
                    min_api,
                    max_api,
                )
                .await
            }
            DaemonRequest::SetOverlayEnabled { id, enabled } => {
                self.handle_set_overlay_enabled(&id, enabled)
            }
            DaemonRequest::RemoveOverlay { id } => self.handle_remove_overlay(&id),
            other => self.handle_input_or_guest_request(other).await,
        }
    }

    async fn handle_input_or_guest_request(&self, request: DaemonRequest) -> DaemonResponse {
        match request {
            DaemonRequest::ListKeymapProfiles => self.handle_list_keymap_profiles(),
            DaemonRequest::GetKeymapProfile { package_name } => {
                self.handle_get_keymap_profile(&package_name)
            }
            DaemonRequest::SaveKeymapProfile { profile_ron } => {
                self.handle_save_keymap_profile(&profile_ron)
            }
            DaemonRequest::DeleteKeymapProfile { package_name } => {
                self.handle_delete_keymap_profile(&package_name)
            }
            DaemonRequest::ListGamepads => self.handle_list_gamepads(),
            DaemonRequest::InjectTouchEvents {
                instance_id,
                events,
            } => self.handle_inject_touch_events(&instance_id, events).await,
            DaemonRequest::NotifyForegroundPackage {
                instance_id,
                package_name,
            } => {
                self.handle_notify_foreground_package(&instance_id, package_name)
                    .await
            }
            other => self.handle_guest_or_store_request(other).await,
        }
    }

    async fn handle_guest_or_store_request(&self, request: DaemonRequest) -> DaemonResponse {
        match request {
            DaemonRequest::ListGuestApps {
                instance_id,
                include_system,
            } => {
                self.handle_list_guest_apps(&instance_id, include_system)
                    .await
            }
            DaemonRequest::InstallLocalApk {
                instance_id,
                package_name,
                apk_paths,
                grant_permissions,
            } => {
                self.handle_install_local_apk(
                    &instance_id,
                    package_name,
                    apk_paths,
                    grant_permissions,
                )
                .await
            }
            DaemonRequest::UninstallApp {
                instance_id,
                package_name,
            } => self.handle_uninstall_app(&instance_id, package_name).await,
            DaemonRequest::LaunchApp {
                instance_id,
                package_name,
                single_window,
            } => {
                self.handle_launch_app(&instance_id, package_name, single_window)
                    .await
            }
            DaemonRequest::StopApp {
                instance_id,
                package_name,
            } => {
                self.handle_simple_guest_rpc(&instance_id, GuestRequest::StopApp { package_name })
                    .await
            }
            DaemonRequest::InjectKeyEvent {
                instance_id,
                keycode,
            } => {
                let resp = self
                    .handle_simple_guest_rpc(&instance_id, GuestRequest::InjectKeyEvent { keycode })
                    .await;
                if resp == DaemonResponse::Ok
                    && let Ok(uuid) = Uuid::parse_str(&instance_id)
                {
                    self.mirror_key_to_followers(uuid, keycode).await;
                }
                resp
            }
            DaemonRequest::SetGuestClipboard { instance_id, text } => {
                self.handle_simple_guest_rpc(&instance_id, GuestRequest::SetClipboard { text })
                    .await
            }
            DaemonRequest::ResizeGuestDisplay {
                instance_id,
                width,
                height,
                dpi,
            } => {
                self.handle_resize_guest_display(&instance_id, width, height, dpi)
                    .await
            }
            DaemonRequest::InputGuestText { instance_id, text } => {
                self.handle_input_guest_text(&instance_id, &text).await
            }
            DaemonRequest::PushFileToGuest {
                instance_id,
                host_path,
            } => {
                self.handle_push_file_to_guest(&instance_id, &host_path)
                    .await
            }
            other => self.handle_store_or_play_request(other).await,
        }
    }

    async fn handle_store_or_play_request(&self, request: DaemonRequest) -> DaemonResponse {
        match request {
            DaemonRequest::HibernateInstance { instance_id } => {
                self.handle_hibernate_instance(&instance_id).await
            }
            DaemonRequest::ClearHibernateState { instance_id } => {
                self.handle_clear_hibernate_state(&instance_id).await
            }
            DaemonRequest::SetGuestAudioMute { instance_id, muted } => {
                self.handle_set_guest_audio_mute(&instance_id, muted).await
            }
            DaemonRequest::InjectGuestGesture {
                instance_id,
                x1,
                y1,
                x2,
                y2,
                duration_ms,
            } => {
                self.handle_inject_guest_gesture(&instance_id, x1, y1, x2, y2, duration_ms)
                    .await
            }
            DaemonRequest::CaptureScreenshot {
                instance_id,
                output_path,
            } => {
                self.handle_capture_screenshot(&instance_id, &output_path)
                    .await
            }
            DaemonRequest::ListHostMediaDevices => self.handle_list_host_media_devices().await,
            DaemonRequest::SetInstanceMediaDevices {
                instance_id,
                enable_audio,
                enable_microphone,
                webcam_device,
            } => {
                self.handle_set_instance_media_devices(
                    &instance_id,
                    enable_audio,
                    enable_microphone,
                    webcam_device,
                )
                .await
            }
            DaemonRequest::SearchStore { query, limit } => {
                self.handle_search_store(&query, limit).await
            }
            DaemonRequest::GetStoreDetails {
                package_name,
                source,
            } => self.handle_get_store_details(&package_name, &source).await,
            DaemonRequest::CheckAppUpdates { instance_id } => {
                self.handle_check_app_updates(&instance_id).await
            }
            DaemonRequest::InstallApp {
                instance_id,
                package_name,
                source,
            } => {
                self.handle_install_store_app(&instance_id, package_name, &source)
                    .await
            }
            DaemonRequest::GetPlayAuthStatus => self.handle_get_play_auth_status().await,
            DaemonRequest::AuthenticatePlayAnonymous { dispenser_url } => {
                self.handle_authenticate_play_anonymous(dispenser_url).await
            }
            DaemonRequest::SetPlaySession {
                email,
                auth_token,
                gsf_id,
            } => {
                self.handle_set_play_session(email, auth_token, gsf_id)
                    .await
            }
            DaemonRequest::ClearPlaySession => self.handle_clear_play_session().await,
            other => self.handle_phase7_request(other).await,
        }
    }

    fn handle_handshake(&self, client_name: &str, protocol_version: u32) -> DaemonResponse {
        let _ = self.started_at;
        info!(client_name, protocol_version, "daemon client connected");
        if protocol_version != DAEMON_PROTOCOL_VERSION {
            return DaemonResponse::Error {
                code: "protocol_mismatch".into(),
                message: format!(
                    "client protocol v{protocol_version} does not match daemon v{DAEMON_PROTOCOL_VERSION}"
                ),
            };
        }
        DaemonResponse::HandshakeAck {
            daemon_version: cosmodroid_core::APP_VERSION.to_string(),
            protocol_version: DAEMON_PROTOCOL_VERSION,
        }
    }

    async fn handle_status(&self) -> DaemonResponse {
        let instances = self.repo.list_instances().unwrap_or_default();
        let mut running_instances = 0usize;
        for inst in &instances {
            if matches!(
                self.hypervisor.state(inst.id).await,
                Ok(InstanceState::Running | InstanceState::Paused | InstanceState::Starting)
            ) {
                running_instances += 1;
            }
        }
        let installed_images = self
            .images
            .list_installed_manifests()
            .map_or(0, |v| v.len());

        DaemonResponse::DaemonStatus {
            uptime_secs: self.started_at.elapsed().as_secs(),
            running_instances,
            installed_images,
        }
    }

    async fn handle_list_instances(&self) -> DaemonResponse {
        let instances = match self.repo.list_instances() {
            Ok(list) => list,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "storage_error".into(),
                    message: err.to_string(),
                };
            }
        };

        let mut items = Vec::with_capacity(instances.len());
        for inst in instances {
            let state = self
                .hypervisor
                .state(inst.id)
                .await
                .unwrap_or(InstanceState::Stopped);
            let mut summary = to_summary(&inst, state, &self.host_report);
            summary.boot_completed = self.check_or_spawn_boot_probe(&inst, state).await;
            summary.foreground_package = self
                .read_or_spawn_foreground_probe(&inst, summary.boot_completed)
                .await;
            summary.has_hibernate_state =
                cosmodroid_hypervisor::has_hibernate_state(&self.paths.instance_dir(inst.id));
            self.read_or_spawn_notification_probe(&inst, summary.boot_completed)
                .await;
            items.push(summary);
        }

        DaemonResponse::Instances { items }
    }

    async fn read_or_spawn_foreground_probe(
        &self,
        inst: &InstanceConfig,
        boot_completed: bool,
    ) -> Option<String> {
        if !boot_completed {
            self.foreground_packages.lock().await.remove(&inst.id);
            return None;
        }
        let current = self.foreground_packages.lock().await.get(&inst.id).cloned();
        {
            let mut in_flight = self.foreground_probe_in_flight.lock().await;
            if !in_flight.insert(inst.id) {
                return current;
            }
        }

        let uuid = inst.id;
        let port = crate::adb_bridge::adb_port_for_cid(inst.vsock_cid);
        let fg_map = Arc::clone(&self.foreground_packages);
        let in_flight_set = Arc::clone(&self.foreground_probe_in_flight);
        let events = self.events.clone();

        tokio::spawn(async move {
            if let Some(pkg) = crate::adb_bridge::query_foreground_package(port).await {
                let changed = {
                    let mut guard = fg_map.lock().await;
                    let prev = guard.get(&uuid).cloned();
                    if prev.as_deref() == Some(pkg.as_str()) {
                        false
                    } else {
                        guard.insert(uuid, pkg.clone());
                        true
                    }
                };
                if changed {
                    let _ = events.send(DaemonEvent::ForegroundPackageChanged {
                        instance_id: uuid.to_string(),
                        package_name: pkg,
                    });
                }
            }
            in_flight_set.lock().await.remove(&uuid);
        });
        current
    }

    async fn check_or_spawn_boot_probe(&self, inst: &InstanceConfig, state: InstanceState) -> bool {
        if !matches!(state, InstanceState::Running | InstanceState::Paused) {
            self.boot_ready_instances.lock().await.remove(&inst.id);
            return false;
        }
        if self.boot_ready_instances.lock().await.contains(&inst.id) {
            return true;
        }
        {
            let mut in_flight = self.boot_probe_in_flight.lock().await;
            if !in_flight.insert(inst.id) {
                return false;
            }
        }

        let uuid = inst.id;
        let port = crate::adb_bridge::adb_port_for_cid(inst.vsock_cid);
        let guest_unix = self.paths.runtime_dir.join(format!("guest-{uuid}.sock"));
        let ready_set = Arc::clone(&self.boot_ready_instances);
        let in_flight_set = Arc::clone(&self.boot_probe_in_flight);
        let events = self.events.clone();

        tokio::spawn(async move {
            let ready = if guest_unix.exists() {
                GuestClient::connect(&GuestEndpoint::UnixSocket(guest_unix.clone()))
                    .await
                    .is_ok()
            } else {
                crate::adb_bridge::check_boot_completed(port).await
            };
            if ready {
                if !guest_unix.exists() {
                    let _ = crate::adb_bridge::apply_immersive_zero_bars(port).await;
                }
                ready_set.lock().await.insert(uuid);
                let _ = events.send(DaemonEvent::InstanceStateChanged {
                    instance_id: uuid.to_string(),
                    state: "running".into(),
                });
            }
            in_flight_set.lock().await.remove(&uuid);
        });
        false
    }

    fn handle_create_instance(
        &self,
        name: String,
        image_id: String,
        device_profile_id: &str,
    ) -> DaemonResponse {
        let Some(profile) = DeviceProfile::built_in_presets()
            .into_iter()
            .find(|p| p.id == device_profile_id)
        else {
            return DaemonResponse::Error {
                code: "unknown_profile".into(),
                message: format!("unknown device profile '{device_profile_id}'"),
            };
        };

        let cid = match self.repo.allocate_next_vsock_cid() {
            Ok(cid) => cid,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "cid_allocation_failed".into(),
                    message: err.to_string(),
                };
            }
        };

        let mut instance = InstanceConfig::new_default(name, image_id, cid);
        instance.display = profile.default_display;
        instance.device_profile = profile;

        if let Err(err) = self.repo.save_instance(&instance) {
            return DaemonResponse::Error {
                code: "storage_error".into(),
                message: err.to_string(),
            };
        }

        DaemonResponse::InstanceCreated {
            summary: to_summary(&instance, InstanceState::Stopped, &self.host_report),
        }
    }

    async fn handle_delete_instance(&self, instance_id: &str) -> DaemonResponse {
        let Ok(uuid) = Uuid::parse_str(instance_id) else {
            return invalid_uuid(instance_id);
        };

        if matches!(
            self.hypervisor.state(uuid).await,
            Ok(InstanceState::Running | InstanceState::Paused | InstanceState::Starting)
        ) && let Err(err) = self.hypervisor.stop(uuid).await
        {
            return DaemonResponse::Error {
                code: "stop_failed".into(),
                message: err.to_string(),
            };
        }
        self.boot_ready_instances.lock().await.remove(&uuid);

        match self.repo.delete_instance(uuid) {
            Ok(()) => DaemonResponse::Ok,
            Err(err) => DaemonResponse::Error {
                code: "delete_failed".into(),
                message: err.to_string(),
            },
        }
    }

    async fn handle_start_instance(&self, instance_id: &str) -> DaemonResponse {
        let Ok(uuid) = Uuid::parse_str(instance_id) else {
            return invalid_uuid(instance_id);
        };

        let config = match self.repo.get_instance(uuid) {
            Ok(cfg) => cfg,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "not_found".into(),
                    message: err.to_string(),
                };
            }
        };

        let boot_files = match self.images.resolve_boot_files(&config.image_id) {
            Ok(files) => files,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "image_not_ready".into(),
                    message: format!(
                        "{err}. Download an Android image from the Library view or run `cosmodroid image pull` first."
                    ),
                };
            }
        };

        let userdata_disk = self.paths.instance_dir(uuid).join("userdata.qcow2");
        if let Err(err) =
            ensure_userdata_disk(&userdata_disk, config.resources.userdata_quota_gib).await
        {
            return DaemonResponse::Error {
                code: "disk_error".into(),
                message: err.to_string(),
            };
        }

        let (display_dbus_addr, vnc_socket_path, display_socket) =
            self.resolve_display_endpoints(uuid);
        let qmp_socket = match config.hypervisor {
            HypervisorKind::Qemu => self.paths.runtime_dir.join(format!("qmp-{uuid}.sock")),
            HypervisorKind::Crosvm => self.paths.crosvm_control_socket(uuid),
        };
        let resolved_gpu = resolve_gpu_backend(config.gpu_backend, &self.host_report);
        let api_level = self
            .images
            .load_installed_manifest(&config.image_id)
            .map_or(config.device_profile.sdk_version, |m| m.android_api_level);
        let overlay_erofs_mounts = self
            .overlays
            .compatible_overlays_for(api_level, &config.disabled_overlays)
            .unwrap_or_default()
            .into_iter()
            .map(|(rec, path)| OverlayMount { id: rec.id, path })
            .collect();

        let (hibernate_resume_path, webcam_usb) = self.resolve_stage3_launch_extras(
            uuid,
            &config,
            boot_files.boot_iso_path.is_some(),
            resolved_gpu,
        );

        let artifacts = LaunchArtifacts {
            kernel_path: boot_files.kernel_path,
            initrd_path: boot_files.initrd_path,
            system_erofs_path: boot_files.system_erofs_path,
            vendor_erofs_path: boot_files.vendor_erofs_path,
            boot_iso_path: boot_files.boot_iso_path,
            userdata_disk_path: userdata_disk,
            overlay_erofs_mounts,
            qmp_socket_path: qmp_socket,
            display_dbus_addr,
            vnc_socket_path,
            adb_host_port: Some(crate::adb_bridge::adb_port_for_cid(config.vsock_cid)),
            virtiofs_socket_path: None,
            passt_socket_path: None,
            hibernate_resume_path,
            webcam_usb,
            resolved_gpu,
        };

        self.boot_ready_instances.lock().await.remove(&uuid);
        self.broadcast_state(uuid, "starting");
        match self.hypervisor.start(&config, &artifacts).await {
            Ok(()) => {
                self.tray.set_status_text("Android Motoru Aktif").await;
                self.broadcast_state(uuid, "running");
                self.check_and_emit_budget_warning().await;
                DaemonResponse::InstanceDisplayReady {
                    instance_id: uuid.to_string(),
                    display_socket,
                }
            }
            Err(err) => {
                self.broadcast_state(uuid, "failed");
                DaemonResponse::Error {
                    code: "start_failed".into(),
                    message: err.to_string(),
                }
            }
        }
    }

    fn resolve_stage3_launch_extras(
        &self,
        uuid: Uuid,
        config: &InstanceConfig,
        iso_mode: bool,
        resolved_gpu: cosmodroid_core::GpuBackend,
    ) -> (Option<PathBuf>, Option<(u16, u16)>) {
        let global_cfg = self.repo.load_global_config().unwrap_or_default();
        let inst_dir = self.paths.instance_dir(uuid);
        let hibernate_resume_path = if global_cfg.enable_instant_resume {
            let expected_fp =
                cosmodroid_hypervisor::compute_vm_fingerprint(config, iso_mode, resolved_gpu);
            cosmodroid_hypervisor::valid_hibernate_state_path(&inst_dir, &expected_fp)
        } else {
            None
        };
        let webcam_usb = config.webcam_device.as_deref().and_then(|sel| {
            let cams = media_hw::enumerate_v4l2_webcams();
            media_hw::resolve_webcam_usb_id(sel, &cams)
        });
        (hibernate_resume_path, webcam_usb)
    }

    fn resolve_display_endpoints(&self, uuid: Uuid) -> (Option<String>, Option<PathBuf>, String) {
        let display_mode = std::env::var("COSMODROID_DISPLAY_MODE")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let prefer_dbus = self
            .repo
            .load_global_config()
            .is_ok_and(|c| c.prefer_dbus_gpu_display);
        let effective_mode = if display_mode.is_empty() && prefer_dbus {
            "dbus"
        } else {
            display_mode.as_str()
        };
        let vnc_sock = self.paths.runtime_dir.join(format!("vnc-{uuid}.sock"));
        match effective_mode {
            "dbus" => {
                let dbus_path = self.paths.runtime_dir.join(format!("display-{uuid}.sock"));
                let sock = format!("unix:path={}", dbus_path.display());
                // Provide fallback VNC path too so QEMU builds without `-display dbus` still boot embedded.
                (
                    Some(sock),
                    Some(vnc_sock),
                    format!("dbus+unix://{}", dbus_path.display()),
                )
            }
            "native" | "window" => (None, None, "native-window".to_string()),
            _ => {
                let uri = format!("vnc+unix://{}", vnc_sock.display());
                (None, Some(vnc_sock), uri)
            }
        }
    }

    async fn handle_stop_instance(&self, instance_id: &str) -> DaemonResponse {
        let Ok(uuid) = Uuid::parse_str(instance_id) else {
            return invalid_uuid(instance_id);
        };
        self.broadcast_state(uuid, "stopping");
        match self.hypervisor.stop(uuid).await {
            Ok(()) => {
                self.boot_ready_instances.lock().await.remove(&uuid);
                self.seen_notifications.lock().await.remove(&uuid);
                self.notif_last_poll.lock().await.remove(&uuid);
                self.tray.set_status_text("Android Motoru Beklemede").await;
                self.broadcast_state(uuid, "stopped");
                DaemonResponse::Ok
            }
            Err(err) => DaemonResponse::Error {
                code: "stop_failed".into(),
                message: err.to_string(),
            },
        }
    }

    async fn handle_pause_instance(&self, instance_id: &str) -> DaemonResponse {
        let Ok(uuid) = Uuid::parse_str(instance_id) else {
            return invalid_uuid(instance_id);
        };
        match self.hypervisor.pause(uuid).await {
            Ok(()) => {
                self.tray.set_status_text("Eco-Uyku (0 FPS)").await;
                self.broadcast_state(uuid, "paused");
                DaemonResponse::Ok
            }
            Err(err) => DaemonResponse::Error {
                code: "pause_failed".into(),
                message: err.to_string(),
            },
        }
    }

    async fn handle_resume_instance(&self, instance_id: &str) -> DaemonResponse {
        let Ok(uuid) = Uuid::parse_str(instance_id) else {
            return invalid_uuid(instance_id);
        };
        match self.hypervisor.resume(uuid).await {
            Ok(()) => {
                self.tray.set_status_text("Android Motoru Aktif").await;
                self.broadcast_state(uuid, "running");
                DaemonResponse::Ok
            }
            Err(err) => DaemonResponse::Error {
                code: "resume_failed".into(),
                message: err.to_string(),
            },
        }
    }

    async fn handle_download_image(&self, image_id: &str) -> DaemonResponse {
        let catalog = match self.images.fetch_catalog().await {
            Ok(items) => items,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "catalog_fetch_failed".into(),
                    message: err.to_string(),
                };
            }
        };

        let manifest = catalog
            .iter()
            .find(|m| m.id == image_id)
            .or_else(|| {
                if image_id.is_empty() || image_id == "default" || image_id == "aosp-15-x86_64" {
                    catalog
                        .iter()
                        .find(|m| m.channel == cosmodroid_core::ImageChannel::Stable)
                        .or_else(|| catalog.first())
                } else {
                    None
                }
            })
            .cloned();

        let Some(manifest) = manifest else {
            return DaemonResponse::Error {
                code: "image_not_found".into(),
                message: format!("image '{image_id}' not found in catalog"),
            };
        };

        let (tx, mut rx) = mpsc::unbounded_channel::<DownloadProgress>();
        let events_tx = self.events.clone();
        let id_owned = manifest.id.clone();
        let forwarder = tokio::spawn(async move {
            while let Some(prog) = rx.recv().await {
                let _ = events_tx.send(DaemonEvent::ImageDownloadProgress {
                    image_id: id_owned.clone(),
                    artifact: prog.artifact_filename,
                    downloaded_bytes: prog.downloaded_bytes,
                    total_bytes: prog.total_bytes,
                });
            }
        });

        let result = self
            .images
            .install_image_with_progress(&manifest, Some(tx))
            .await;
        let _ = forwarder.await;

        match result {
            Ok(_) => DaemonResponse::Ok,
            Err(err) => DaemonResponse::Error {
                code: "download_failed".into(),
                message: err.to_string(),
            },
        }
    }

    fn broadcast_state(&self, instance_id: Uuid, state: &str) {
        let _ = self.events.send(DaemonEvent::InstanceStateChanged {
            instance_id: instance_id.to_string(),
            state: state.to_string(),
        });
    }
}

/// Runs the `cosmodroid-daemon` Unix domain socket accept loop until `shutdown_rx` signals `true`.
pub async fn serve_unix_socket(
    socket_path: &Path,
    orchestrator: Arc<Orchestrator>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Result<(), DaemonError> {
    if let Some(parent) = socket_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    if socket_path.exists() {
        let _ = tokio::fs::remove_file(socket_path).await;
    }

    let listener = UnixListener::bind(socket_path)?;
    info!(socket = %socket_path.display(), "cosmodroid-daemon listening");

    loop {
        tokio::select! {
            accept_res = listener.accept() => {
                match accept_res {
                    Ok((stream, _)) => {
                        let orch = Arc::clone(&orchestrator);
                        tokio::spawn(async move {
                            if let Err(err) = serve_client_connection(stream, orch).await {
                                debug!(%err, "daemon client disconnected");
                            }
                        });
                    }
                    Err(err) => warn!(%err, "failed accepting daemon socket connection"),
                }
            }
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    info!("cosmodroid-daemon shutting down cleanly");
                    break;
                }
            }
        }
    }

    let _ = tokio::fs::remove_file(socket_path).await;
    Ok(())
}

async fn serve_client_connection(
    mut stream: UnixStream,
    orchestrator: Arc<Orchestrator>,
) -> Result<(), ProtoError> {
    loop {
        let envelope: DaemonEnvelope = match read_typed_frame(&mut stream).await {
            Ok(env) => env,
            Err(ProtoError::Io(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                return Ok(());
            }
            Err(err) => return Err(err),
        };

        let DaemonPayload::Request(req) = envelope.payload else {
            continue;
        };

        let is_subscribe = matches!(req, DaemonRequest::SubscribeEvents);
        let resp = orchestrator.handle_request(req).await;
        write_typed_frame(
            &mut stream,
            &DaemonEnvelope {
                id: envelope.id,
                payload: DaemonPayload::Response(resp),
            },
        )
        .await?;

        if is_subscribe {
            let mut rx = orchestrator.subscribe_events();
            while let Ok(evt) = rx.recv().await {
                write_typed_frame(
                    &mut stream,
                    &DaemonEnvelope {
                        id: 0,
                        payload: DaemonPayload::Event(evt),
                    },
                )
                .await?;
            }
            return Ok(());
        }
    }
}

fn to_summary(inst: &InstanceConfig, state: InstanceState, report: &HostReport) -> InstanceSummary {
    let resolved_gpu = resolve_gpu_backend(inst.gpu_backend, report);
    InstanceSummary {
        id: inst.id.to_string(),
        name: inst.name.clone(),
        image_id: inst.image_id.clone(),
        state: format!("{state:?}").to_ascii_lowercase(),
        gpu_backend: resolved_gpu.label().to_string(),
        vsock_cid: inst.vsock_cid,
        display_width: inst.display.width,
        display_height: inst.display.height,
        hypervisor: inst.hypervisor.as_str().to_string(),
        vcpus: inst.resources.vcpus,
        memory_mib: inst.resources.memory_mib,
        fps_limit: inst.fps_limit,
        group: inst.group.clone(),
        eco_mode_enabled: inst.eco_mode.enabled,
        eco_target_fps: inst.eco_mode.target_fps,
        boot_completed: false,
        foreground_package: None,
        has_hibernate_state: false,
        enable_microphone: inst.enable_microphone,
        webcam_device: inst.webcam_device.clone(),
    }
}

fn invalid_uuid(raw: &str) -> DaemonResponse {
    DaemonResponse::Error {
        code: "invalid_uuid".into(),
        message: format!("'{raw}' is not a valid instance UUID"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use chrono::Utc;
    use cosmodroid_core::{
        AndroidAbi, ArtifactRole, GpuBackend, HypervisorKind, ImageArtifact, ImageChannel,
        ImageManifest,
    };
    use cosmodroid_doctor::ReadinessLevel;
    use cosmodroid_hypervisor::HypervisorError;
    use semver::Version;
    use std::collections::HashMap;
    use tokio::sync::Mutex;

    struct FakeHypervisor {
        states: Mutex<HashMap<Uuid, InstanceState>>,
    }

    impl FakeHypervisor {
        fn new() -> Self {
            Self {
                states: Mutex::new(HashMap::new()),
            }
        }
    }

    #[async_trait]
    impl HypervisorBackend for FakeHypervisor {
        fn kind(&self) -> HypervisorKind {
            HypervisorKind::Qemu
        }

        async fn start(
            &self,
            config: &InstanceConfig,
            _artifacts: &LaunchArtifacts,
        ) -> Result<(), HypervisorError> {
            self.states
                .lock()
                .await
                .insert(config.id, InstanceState::Running);
            Ok(())
        }

        async fn stop(&self, instance_id: Uuid) -> Result<(), HypervisorError> {
            self.states
                .lock()
                .await
                .insert(instance_id, InstanceState::Stopped);
            Ok(())
        }

        async fn pause(&self, instance_id: Uuid) -> Result<(), HypervisorError> {
            self.states
                .lock()
                .await
                .insert(instance_id, InstanceState::Paused);
            Ok(())
        }

        async fn resume(&self, instance_id: Uuid) -> Result<(), HypervisorError> {
            self.states
                .lock()
                .await
                .insert(instance_id, InstanceState::Running);
            Ok(())
        }

        async fn state(&self, instance_id: Uuid) -> Result<InstanceState, HypervisorError> {
            Ok(*self
                .states
                .lock()
                .await
                .get(&instance_id)
                .unwrap_or(&InstanceState::Stopped))
        }
    }

    fn seed_dummy_image(paths: &CosmoDroidPaths, image_id: &str) {
        let dir = paths.image_dir(image_id);
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["vmlinuz", "initrd.img", "system.erofs", "vendor.erofs"] {
            std::fs::write(dir.join(f), b"stub").unwrap();
        }
        let manifest = ImageManifest {
            id: image_id.into(),
            name: "Dummy AOSP".into(),
            android_api_level: 35,
            android_version: "15".into(),
            release_version: Version::new(0, 1, 0),
            channel: ImageChannel::Stable,
            primary_abi: AndroidAbi::X86_64,
            supports_16k_pages: true,
            published_at: Utc::now(),
            artifacts: vec![
                dummy_artifact(ArtifactRole::BootKernel, "vmlinuz"),
                dummy_artifact(ArtifactRole::Initrd, "initrd.img"),
                dummy_artifact(ArtifactRole::SystemErofs, "system.erofs"),
                dummy_artifact(ArtifactRole::VendorErofs, "vendor.erofs"),
            ],
        };
        std::fs::write(dir.join("manifest.json"), serde_json_string(&manifest)).unwrap();
    }

    fn dummy_artifact(role: ArtifactRole, name: &str) -> ImageArtifact {
        ImageArtifact {
            role,
            filename: name.into(),
            download_url: format!("https://example.invalid/{name}"),
            mirror_urls: Vec::new(),
            sha256: "0".repeat(64),
            compressed_bytes: 4,
            uncompressed_bytes: 4,
        }
    }

    fn serde_json_string(m: &ImageManifest) -> String {
        format!(
            r#"{{"id":"{}","name":"{}","android_api_level":{},"android_version":"{}","release_version":"{}","channel":"stable","primary_abi":"x86_64","supports_16k_pages":true,"published_at":"{}","artifacts":[{{"role":"boot_kernel","filename":"vmlinuz","download_url":"https://example.invalid/vmlinuz","sha256":"{}","compressed_bytes":4,"uncompressed_bytes":4}},{{"role":"initrd","filename":"initrd.img","download_url":"https://example.invalid/initrd.img","sha256":"{}","compressed_bytes":4,"uncompressed_bytes":4}},{{"role":"system_erofs","filename":"system.erofs","download_url":"https://example.invalid/system.erofs","sha256":"{}","compressed_bytes":4,"uncompressed_bytes":4}},{{"role":"vendor_erofs","filename":"vendor.erofs","download_url":"https://example.invalid/vendor.erofs","sha256":"{}","compressed_bytes":4,"uncompressed_bytes":4}}]}}"#,
            m.id,
            m.name,
            m.android_api_level,
            m.android_version,
            m.release_version,
            m.published_at.to_rfc3339(),
            "0".repeat(64),
            "0".repeat(64),
            "0".repeat(64),
            "0".repeat(64),
        )
    }

    fn test_host_report() -> HostReport {
        HostReport {
            arch: "x86_64".into(),
            readiness: ReadinessLevel::Ready,
            recommended_hypervisor: HypervisorKind::Qemu,
            recommended_gpu_backend: GpuBackend::Venus,
            recommended_vcpus: 4,
            recommended_memory_mib: 4096,
            cosmic_detected: true,
            crosvm_available: true,
            crosvm_supports_gfxstream: true,
            total_host_ram_mib: 16_384,
            gpus: Vec::new(),
            checks: Vec::new(),
        }
    }

    #[tokio::test]
    async fn daemon_unix_socket_end_to_end_instance_lifecycle() {
        let root = std::env::temp_dir().join(format!("cosmodroid-daemon-{}", Uuid::new_v4()));
        let paths = CosmoDroidPaths::under_root(&root);
        paths.ensure_all().unwrap();
        seed_dummy_image(&paths, "aosp-15-x86_64");

        let sock = paths.daemon_socket();
        let orch = Arc::new(Orchestrator::with_components(
            paths.clone(),
            ConfigRepository::new(paths.clone()),
            Arc::new(FakeHypervisor::new()),
            HttpImageManager::with_catalog_url(paths.clone(), "http://127.0.0.1:9/catalog.json")
                .unwrap(),
            test_host_report(),
        ));

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let sock_clone = sock.clone();
        let server_task =
            tokio::spawn(async move { serve_unix_socket(&sock_clone, orch, shutdown_rx).await });

        // Wait briefly for listener bind
        for _ in 0..20 {
            if sock.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }

        let mut client = DaemonClient::connect(&sock, "integration-test")
            .await
            .unwrap();

        let created = client
            .call(DaemonRequest::CreateInstance {
                name: "Test VM".into(),
                image_id: "aosp-15-x86_64".into(),
                device_profile_id: "asus-rog-phone-9".into(),
            })
            .await
            .unwrap();
        let DaemonResponse::InstanceCreated { summary } = created else {
            panic!("expected InstanceCreated, got {created:?}");
        };

        // Pre-create dummy userdata.qcow2 so test runs even on hosts without qemu-img installed
        let inst_uuid = Uuid::parse_str(&summary.id).unwrap();
        std::fs::write(
            paths.instance_dir(inst_uuid).join("userdata.qcow2"),
            b"stub",
        )
        .unwrap();

        let started = client
            .call(DaemonRequest::StartInstance {
                instance_id: summary.id.clone(),
            })
            .await
            .unwrap();
        assert!(matches!(
            started,
            DaemonResponse::InstanceDisplayReady { .. }
        ));

        assert_eq!(
            client
                .call(DaemonRequest::PauseInstance {
                    instance_id: summary.id.clone()
                })
                .await
                .unwrap(),
            DaemonResponse::Ok
        );
        assert_eq!(
            client
                .call(DaemonRequest::ResumeInstance {
                    instance_id: summary.id.clone()
                })
                .await
                .unwrap(),
            DaemonResponse::Ok
        );
        assert_eq!(
            client
                .call(DaemonRequest::StopInstance {
                    instance_id: summary.id.clone()
                })
                .await
                .unwrap(),
            DaemonResponse::Ok
        );
        assert_eq!(
            client
                .call(DaemonRequest::DeleteInstance {
                    instance_id: summary.id
                })
                .await
                .unwrap(),
            DaemonResponse::Ok
        );

        let _ = shutdown_tx.send(true);
        server_task.await.unwrap().unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn daemon_forwards_guest_agent_rpcs_end_to_end() {
        let short_tag = &Uuid::new_v4().to_string()[..8];
        let root = std::env::temp_dir().join(format!("cd-{short_tag}"));
        let paths = CosmoDroidPaths::under_root(&root);
        paths.ensure_all().unwrap();

        let repo = ConfigRepository::new(paths.clone());
        let inst = InstanceConfig::new_default("Guest Test", "aosp-15-x86_64", 10);
        repo.save_instance(&inst).unwrap();

        // Start a real cosmodroid-guest-agent server on the instance's runtime Unix socket
        let guest_sock = paths.runtime_dir.join(format!("guest-{}.sock", inst.id));
        let mock_android = Arc::new(cosmodroid_guest_agent::MockAndroidSystem::with_defaults());
        let mock_handle = Arc::clone(&mock_android);
        let (guest_stop_tx, guest_stop_rx) = watch::channel(false);
        let guest_sock_clone = guest_sock.clone();
        let guest_task = tokio::spawn(async move {
            cosmodroid_guest_agent::serve_unix_socket(
                &guest_sock_clone,
                cosmodroid_guest_agent::AgentIdentity::default(),
                mock_android,
                guest_stop_rx,
            )
            .await
        });

        for _ in 0..40 {
            if guest_sock.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(guest_sock.exists(), "guest-agent socket failed to bind");

        let orch = Orchestrator::with_components(
            paths.clone(),
            repo,
            Arc::new(FakeHypervisor::new()),
            HttpImageManager::with_catalog_url(paths.clone(), "http://127.0.0.1:9/catalog.json")
                .unwrap(),
            test_host_report(),
        );

        let id_str = inst.id.to_string();

        // 1. Install a Split-APK through Orchestrator -> GuestClient -> guest-agent
        let install_res = orch
            .handle_request(DaemonRequest::InstallLocalApk {
                instance_id: id_str.clone(),
                package_name: "com.example.cosmicgame".into(),
                apk_paths: vec![
                    "/mnt/cosmodroid/base.apk".into(),
                    "/mnt/cosmodroid/split_x86_64.apk".into(),
                ],
                grant_permissions: true,
            })
            .await;
        assert_eq!(install_res, DaemonResponse::Ok);

        // 2. List installed apps and confirm the newly installed package appears
        let DaemonResponse::GuestApps { apps } = orch
            .handle_request(DaemonRequest::ListGuestApps {
                instance_id: id_str.clone(),
                include_system: false,
            })
            .await
        else {
            panic!("expected GuestApps response");
        };
        assert!(
            apps.iter()
                .any(|a| a.package_name == "com.example.cosmicgame")
        );

        // 3. Launch app, inject BACK key, sync clipboard, stop app
        let ops = [
            DaemonRequest::LaunchApp {
                instance_id: id_str.clone(),
                package_name: "com.example.cosmicgame".into(),
                single_window: false,
            },
            DaemonRequest::InjectKeyEvent {
                instance_id: id_str.clone(),
                keycode: cosmodroid_proto::keycodes::KEYCODE_BACK,
            },
            DaemonRequest::SetGuestClipboard {
                instance_id: id_str.clone(),
                text: "copied-from-cosmic".into(),
            },
            DaemonRequest::StopApp {
                instance_id: id_str,
                package_name: "com.example.cosmicgame".into(),
            },
        ];
        for op in ops {
            assert_eq!(orch.handle_request(op).await, DaemonResponse::Ok);
        }

        assert_eq!(mock_handle.last_clipboard().await, "copied-from-cosmic");
        assert_eq!(
            mock_handle.recorded_key_events().await,
            vec![cosmodroid_proto::keycodes::KEYCODE_BACK]
        );

        let _ = guest_stop_tx.send(true);
        guest_task.await.unwrap().unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    async fn spawn_mock_fdroid_http_server() -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let pkg_json = format!(
            r#"{{"packageName":"org.videolan.vlc","title":"VLC","summary":"Open-source media player","iconUrl":"http://{addr}/icon.png","suggestedVersionCode":305,"packages":[{{"versionName":"3.5","versionCode":305,"size":12}}]}}"#
        );

        tokio::spawn(async move {
            for _ in 0..16 {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or_default();

                let (status, ct, body): (&str, &str, Vec<u8>) = if first_line
                    .contains("/api/search_apps")
                {
                    (
                        "200 OK",
                        "application/json",
                        br#"{"apps":[{"name":"VLC","summary":"Open-source media player","icon":null,"url":"https://f-droid.org/en/packages/org.videolan.vlc/"}]}"#.to_vec(),
                    )
                } else if first_line.contains("/api/v1/packages/org.videolan.vlc") {
                    ("200 OK", "application/json", pkg_json.as_bytes().to_vec())
                } else if first_line.contains("/repo/org.videolan.vlc_305.apk") {
                    (
                        "200 OK",
                        "application/vnd.android.package-archive",
                        b"fake-vlc-apk".to_vec(),
                    )
                } else if first_line.contains("/icon.png") {
                    ("200 OK", "image/png", b"\x89PNG\r\n\x1a\nvlc-icon".to_vec())
                } else {
                    ("404 Not Found", "text/plain", b"not found".to_vec())
                };

                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(&body).await;
            }
        });

        format!("http://{addr}")
    }

    async fn setup_store_test_orchestrator() -> (
        PathBuf,
        PathBuf,
        InstanceConfig,
        Orchestrator,
        watch::Sender<bool>,
        tokio::task::JoinHandle<Result<(), std::io::Error>>,
    ) {
        let short_tag = &Uuid::new_v4().to_string()[..8];
        let root = std::env::temp_dir().join(format!("cd-st-{short_tag}"));
        let paths = CosmoDroidPaths::under_root(&root);
        paths.ensure_all().unwrap();
        let apps_dir = root.join("applications");

        let repo = ConfigRepository::new(paths.clone());
        let inst = InstanceConfig::new_default("Store Test VM", "aosp-15-x86_64", 11);
        repo.save_instance(&inst).unwrap();

        let guest_sock = paths.runtime_dir.join(format!("guest-{}.sock", inst.id));
        let mock_android = Arc::new(cosmodroid_guest_agent::MockAndroidSystem::with_defaults());
        let (guest_stop_tx, guest_stop_rx) = watch::channel(false);
        let sock_clone = guest_sock.clone();
        let guest_task = tokio::spawn(async move {
            cosmodroid_guest_agent::serve_unix_socket(
                &sock_clone,
                cosmodroid_guest_agent::AgentIdentity::default(),
                mock_android,
                guest_stop_rx,
            )
            .await
        });
        for _ in 0..40 {
            if guest_sock.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(guest_sock.exists(), "guest-agent socket failed to bind");

        let base = spawn_mock_fdroid_http_server().await;
        let fdroid = Arc::new(
            cosmodroid_store::FDroidProvider::with_config(cosmodroid_store::FDroidConfig {
                search_base_url: base.clone(),
                api_base_url: format!("{base}/api/v1"),
                repo_base_url: format!("{base}/repo"),
            })
            .unwrap(),
        );
        let store = StoreAggregator::new(vec![fdroid], Some(paths.store_cache_dir())).unwrap();
        let orch = Orchestrator::with_components(
            paths.clone(),
            repo,
            Arc::new(FakeHypervisor::new()),
            HttpImageManager::with_catalog_url(paths, "http://127.0.0.1:9/catalog.json").unwrap(),
            test_host_report(),
        )
        .with_store(store)
        .with_applications_dir(Some(apps_dir.clone()));

        (root, apps_dir, inst, orch, guest_stop_tx, guest_task)
    }

    #[tokio::test]
    async fn daemon_store_details_icons_updates_uninstall_and_play_auth() {
        let (root, apps_dir, inst, orch, guest_stop_tx, guest_task) =
            setup_store_test_orchestrator().await;
        let id_str = inst.id.to_string();

        // 1. Search + rich details (downloads & caches PNG icon + compatibility note)
        let DaemonResponse::StoreResults { items } = orch
            .handle_request(DaemonRequest::SearchStore {
                query: "vlc".into(),
                limit: 5,
            })
            .await
        else {
            panic!("expected StoreResults");
        };
        assert_eq!(items[0].package_name, "org.videolan.vlc");

        let DaemonResponse::StoreDetails { details } = orch
            .handle_request(DaemonRequest::GetStoreDetails {
                package_name: "org.videolan.vlc".into(),
                source: "auto".into(),
            })
            .await
        else {
            panic!("expected StoreDetails");
        };
        assert!(
            details
                .cached_icon_path
                .as_deref()
                .is_some_and(|p| p.contains("org.videolan.vlc.png"))
        );
        assert!(details.compatibility_note.is_some());

        // 2. One-click install creates .desktop shortcut pointing to the cached PNG icon
        assert_eq!(
            orch.handle_request(DaemonRequest::InstallApp {
                instance_id: id_str.clone(),
                package_name: "org.videolan.vlc".into(),
                source: "auto".into(),
            })
            .await,
            DaemonResponse::Ok
        );
        let desktop_file = apps_dir.join(cosmodroid_core::shortcut_filename("org.videolan.vlc"));
        let desktop_body = std::fs::read_to_string(&desktop_file).unwrap();
        assert!(desktop_body.contains("Name=VLC"));
        assert!(desktop_body.contains("org.videolan.vlc.png"));

        // 3. CheckAppUpdates detects v1 -> v305 upgrade
        let DaemonResponse::AppUpdates { updates } = orch
            .handle_request(DaemonRequest::CheckAppUpdates {
                instance_id: id_str.clone(),
            })
            .await
        else {
            panic!("expected AppUpdates");
        };
        assert!(
            updates.iter().any(|u| {
                u.package_name == "org.videolan.vlc" && u.available_version_code == 305
            })
        );

        // 4. UninstallApp removes guest app AND deletes the .desktop shortcut
        assert_eq!(
            orch.handle_request(DaemonRequest::UninstallApp {
                instance_id: id_str.clone(),
                package_name: "org.videolan.vlc".into(),
            })
            .await,
            DaemonResponse::Ok
        );
        assert!(!desktop_file.exists());

        // 5. Play session set/status/clear lifecycle
        let auth_set = orch
            .handle_request(DaemonRequest::SetPlaySession {
                email: "user@example.invalid".into(),
                auth_token: "tok-123".into(),
                gsf_id: "3999".into(),
            })
            .await;
        assert!(matches!(
            auth_set,
            DaemonResponse::PlayAuthStatus {
                authenticated: true,
                is_anonymous: false,
                ..
            }
        ));
        assert_eq!(
            orch.handle_request(DaemonRequest::ClearPlaySession).await,
            DaemonResponse::Ok
        );

        let _ = guest_stop_tx.send(true);
        guest_task.await.unwrap().unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn daemon_manages_modular_erofs_overlays_end_to_end() {
        let short_tag = &Uuid::new_v4().to_string()[..8];
        let root = std::env::temp_dir().join(format!("cd-ov-{short_tag}"));
        let paths = CosmoDroidPaths::under_root(&root);
        paths.ensure_all().unwrap();

        let src_erofs = root.join("microg.erofs");
        std::fs::write(&src_erofs, b"microg-readonly-erofs-stub").unwrap();

        let orch = Orchestrator::with_components(
            paths.clone(),
            ConfigRepository::new(paths.clone()),
            Arc::new(FakeHypervisor::new()),
            HttpImageManager::with_catalog_url(paths, "http://127.0.0.1:9/catalog.json").unwrap(),
            test_host_report(),
        );

        let DaemonResponse::Overlays { items } = orch
            .handle_request(DaemonRequest::InstallOverlay {
                id: "microg-0.3.6".into(),
                name: "microG GmsCore".into(),
                kind: "microg".into(),
                version: "0.3.6".into(),
                description: "Open-source GMS layer".into(),
                source_path_or_url: src_erofs.display().to_string(),
                expected_sha256: None,
                min_api: Some(34),
                max_api: Some(36),
            })
            .await
        else {
            panic!("expected Overlays response");
        };
        assert_eq!(items.len(), 1);
        assert!(items[0].enabled);
        assert_eq!(items[0].min_api, Some(34));

        let DaemonResponse::Overlays { items } = orch
            .handle_request(DaemonRequest::SetOverlayEnabled {
                id: "microg-0.3.6".into(),
                enabled: false,
            })
            .await
        else {
            panic!("expected Overlays response");
        };
        assert!(!items[0].enabled);

        let DaemonResponse::Overlays { items } = orch
            .handle_request(DaemonRequest::RemoveOverlay {
                id: "microg-0.3.6".into(),
            })
            .await
        else {
            panic!("expected Overlays response");
        };
        assert_eq!(items.len(), 0);

        let _ = std::fs::remove_dir_all(&root);
    }

    fn write_stub_image_manifest(paths: &CosmoDroidPaths, img_id: &str) {
        let dir = paths.image_dir(img_id);
        std::fs::create_dir_all(&dir).unwrap();
        let manifest = ImageManifest {
            id: img_id.into(),
            name: format!("Image {img_id}"),
            android_api_level: 35,
            android_version: "15".into(),
            release_version: Version::new(0, 5, 0),
            channel: ImageChannel::Stable,
            primary_abi: AndroidAbi::X86_64,
            supports_16k_pages: true,
            published_at: Utc::now(),
            artifacts: Vec::new(),
        };
        std::fs::write(
            dir.join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
    }

    #[tokio::test]
    async fn daemon_clones_resets_prunes_images_and_toggles_instance_overlays() {
        let short_tag = &Uuid::new_v4().to_string()[..8];
        let root = std::env::temp_dir().join(format!("cd-p5-{short_tag}"));
        let paths = CosmoDroidPaths::under_root(&root);
        paths.ensure_all().unwrap();

        write_stub_image_manifest(&paths, "aosp-15-used");
        write_stub_image_manifest(&paths, "aosp-14-orphan");

        let orch = Orchestrator::with_components(
            paths.clone(),
            ConfigRepository::new(paths.clone()),
            Arc::new(FakeHypervisor::new()),
            HttpImageManager::with_catalog_url(paths.clone(), "http://127.0.0.1:9/catalog.json")
                .unwrap(),
            test_host_report(),
        );

        let DaemonResponse::InstanceCreated { summary: src } = orch
            .handle_request(DaemonRequest::CreateInstance {
                name: "Primary".into(),
                image_id: "aosp-15-used".into(),
                device_profile_id: "asus-rog-phone-9".into(),
            })
            .await
        else {
            panic!("expected InstanceCreated");
        };
        let src_uuid = Uuid::parse_str(&src.id).unwrap();
        let src_disk = paths.instance_dir(src_uuid).join("userdata.qcow2");
        std::fs::write(&src_disk, b"fake-qcow2-userdata").unwrap();

        // Clone instance (copies userdata disk & allocates new vsock CID)
        let DaemonResponse::InstanceCreated { summary: cloned } = orch
            .handle_request(DaemonRequest::CloneInstance {
                source_id: src.id.clone(),
                new_name: "Clone A".into(),
            })
            .await
        else {
            panic!("expected InstanceCreated on clone");
        };
        assert_ne!(cloned.id, src.id);
        assert_ne!(cloned.vsock_cid, src.vsock_cid);
        let cloned_uuid = Uuid::parse_str(&cloned.id).unwrap();
        assert!(
            paths
                .instance_dir(cloned_uuid)
                .join("userdata.qcow2")
                .is_file()
        );

        // Factory reset removes userdata.qcow2 cleanly
        assert_eq!(
            orch.handle_request(DaemonRequest::ResetInstance {
                instance_id: cloned.id.clone(),
            })
            .await,
            DaemonResponse::Ok
        );
        assert!(
            !paths
                .instance_dir(cloned_uuid)
                .join("userdata.qcow2")
                .exists()
        );

        // Per-instance overlay disable persists on InstanceConfig
        assert_eq!(
            orch.handle_request(DaemonRequest::SetInstanceOverlayDisabled {
                instance_id: src.id.clone(),
                overlay_id: "microg-core".into(),
                disabled: true,
            })
            .await,
            DaemonResponse::Ok
        );
        let updated = orch.repo.get_instance(src_uuid).unwrap();
        assert_eq!(updated.disabled_overlays, vec!["microg-core"]);

        // Removing an in-use image is refused; pruning removes only the orphan image
        let remove_err = orch
            .handle_request(DaemonRequest::RemoveImage {
                image_id: "aosp-15-used".into(),
            })
            .await;
        assert!(matches!(remove_err, DaemonResponse::Error { code, .. } if code == "image_in_use"));

        let DaemonResponse::PrunedImages { removed_ids } =
            orch.handle_request(DaemonRequest::PruneImages).await
        else {
            panic!("expected PrunedImages");
        };
        assert_eq!(removed_ids, vec!["aosp-14-orphan"]);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn daemon_keymapper_profiles_auto_switch_and_touch_injection() {
        let short_tag = &Uuid::new_v4().to_string()[..8];
        let root = std::env::temp_dir().join(format!("cd-p6-{short_tag}"));
        let paths = CosmoDroidPaths::under_root(&root);
        paths.ensure_all().unwrap();
        let repo = ConfigRepository::new(paths.clone());

        let inst = InstanceConfig::new_default("FPS Box", "aosp-15", 7);
        repo.save_instance(&inst).unwrap();
        let guest_sock = paths.runtime_dir.join(format!("guest-{}.sock", inst.id));

        let mock = Arc::new(cosmodroid_guest_agent::MockAndroidSystem::with_defaults());
        let (stop_tx, stop_rx) = watch::channel(false);
        let sock_clone = guest_sock.clone();
        let mock_server = Arc::clone(&mock);
        let agent_task = tokio::spawn(async move {
            cosmodroid_guest_agent::serve_unix_socket(
                &sock_clone,
                cosmodroid_guest_agent::AgentIdentity::default(),
                mock_server,
                stop_rx,
            )
            .await
        });
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;

        let orch = Orchestrator::with_components(
            paths.clone(),
            repo,
            Arc::new(FakeHypervisor::new()),
            HttpImageManager::with_catalog_url(paths, "http://127.0.0.1:9/catalog.json").unwrap(),
            test_host_report(),
        );

        let fps_ron = cosmodroid_input::KeymapProfile::fps_template("com.example.fps")
            .to_ron_pretty()
            .unwrap();
        let DaemonResponse::KeymapProfiles { items } = orch
            .handle_request(DaemonRequest::SaveKeymapProfile {
                profile_ron: fps_ron,
            })
            .await
        else {
            panic!("expected KeymapProfiles");
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].package_name, "com.example.fps");

        let DaemonResponse::ActiveKeymapChanged { profile_name, .. } = orch
            .handle_request(DaemonRequest::NotifyForegroundPackage {
                instance_id: inst.id.to_string(),
                package_name: "com.example.fps".into(),
            })
            .await
        else {
            panic!("expected ActiveKeymapChanged");
        };
        assert!(profile_name.is_some());

        assert_eq!(
            orch.handle_request(DaemonRequest::InjectTouchEvents {
                instance_id: inst.id.to_string(),
                events: vec![cosmodroid_proto::GuestTouchPoint {
                    slot: 0,
                    tracking_id: 1,
                    x_px: 310,
                    y_px: 810,
                    action: cosmodroid_proto::GuestTouchAction::Down,
                }],
            })
            .await,
            DaemonResponse::Ok
        );
        assert_eq!(mock.recorded_touch_events().await.len(), 1);

        assert!(matches!(
            orch.handle_request(DaemonRequest::ListGamepads).await,
            DaemonResponse::Gamepads { .. }
        ));
        let DaemonResponse::KeymapProfiles { items } = orch
            .handle_request(DaemonRequest::DeleteKeymapProfile {
                package_name: "com.example.fps".into(),
            })
            .await
        else {
            panic!("expected KeymapProfiles after delete");
        };
        assert_eq!(items.len(), 0);

        let _ = stop_tx.send(true);
        agent_task.await.unwrap().unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    fn make_phase7_orchestrator(tag: &str) -> (PathBuf, CosmoDroidPaths, Orchestrator) {
        let short_tag = &Uuid::new_v4().to_string()[..8];
        let root = std::env::temp_dir().join(format!("cd-{tag}-{short_tag}"));
        let paths = CosmoDroidPaths::under_root(&root);
        paths.ensure_all().unwrap();
        seed_dummy_image(&paths, "aosp-15-x86_64");
        let repo = ConfigRepository::new(paths.clone());
        let orch = Orchestrator::with_components(
            paths.clone(),
            repo,
            Arc::new(FakeHypervisor::new()),
            HttpImageManager::with_catalog_url(paths.clone(), "http://127.0.0.1:9/catalog.json")
                .unwrap(),
            test_host_report(),
        )
        .with_applications_dir(Some(root.join("desktop-apps")));
        (root, paths, orch)
    }

    fn spawn_mock_guest(
        sock: PathBuf,
        mock: Arc<cosmodroid_guest_agent::MockAndroidSystem>,
        stop_rx: watch::Receiver<bool>,
    ) -> tokio::task::JoinHandle<Result<(), std::io::Error>> {
        tokio::spawn(async move {
            cosmodroid_guest_agent::serve_unix_socket(
                &sock,
                cosmodroid_guest_agent::AgentIdentity::default(),
                mock,
                stop_rx,
            )
            .await
        })
    }

    #[tokio::test]
    async fn daemon_phase7_multi_instance_eco_groups_snapshots_and_layout() {
        let (root, paths, orch) = make_phase7_orchestrator("p7a");
        let inst1 = InstanceConfig::new_default("Farm Alpha", "aosp-15-x86_64", 10);
        let inst2 = InstanceConfig::new_default("Farm Beta", "aosp-15-x86_64", 11);
        orch.repo.save_instance(&inst1).unwrap();
        orch.repo.save_instance(&inst2).unwrap();
        std::fs::write(paths.instance_dir(inst1.id).join("userdata.qcow2"), b"V1").unwrap();
        std::fs::write(paths.instance_dir(inst2.id).join("userdata.qcow2"), b"V2").unwrap();

        let DaemonResponse::InstanceUpdated { summary } = orch
            .handle_request(DaemonRequest::UpdateInstanceConfig {
                instance_id: inst1.id.to_string(),
                vcpus: Some(6),
                memory_mib: Some(8192),
                fps_limit: Some(120),
                display_width: None,
                display_height: None,
                display_dpi: None,
                device_profile_id: None,
                gpu_backend: Some("gfxstream".into()),
                hypervisor: Some("crosvm".into()),
                group: Some(Some("Farm".into())),
            })
            .await
        else {
            panic!("expected InstanceUpdated");
        };
        assert_eq!(summary.hypervisor, "crosvm");
        assert_eq!(summary.group.as_deref(), Some("Farm"));

        let mut cfg2 = orch.repo.get_instance(inst2.id).unwrap();
        cfg2.resources.memory_mib = 6144;
        cfg2.group = Some("Farm".into());
        orch.repo.save_instance(&cfg2).unwrap();

        // Snapshot create + mutate + restore
        assert!(matches!(
            orch.handle_request(DaemonRequest::CreateSnapshot {
                instance_id: inst1.id.to_string(),
                name: "clean-farm".into(),
                description: "Before reroll".into(),
            })
            .await,
            DaemonResponse::SnapshotCreated { .. }
        ));
        std::fs::write(
            paths.instance_dir(inst1.id).join("userdata.qcow2"),
            b"DIRTY",
        )
        .unwrap();
        assert_eq!(
            orch.handle_request(DaemonRequest::RestoreSnapshot {
                instance_id: inst1.id.to_string(),
                name: "clean-farm".into(),
            })
            .await,
            DaemonResponse::Ok
        );
        assert_eq!(
            std::fs::read(paths.instance_dir(inst1.id).join("userdata.qcow2")).unwrap(),
            b"V1"
        );

        let DaemonResponse::BatchResult { succeeded, .. } = orch
            .handle_request(DaemonRequest::BatchGroupAction {
                group: "Farm".into(),
                action: "start".into(),
                stagger_delay_secs: Some(0),
            })
            .await
        else {
            panic!("expected BatchResult");
        };
        assert_eq!(succeeded.len(), 2);

        let DaemonResponse::TelemetryReport { instances, budget } =
            orch.handle_request(DaemonRequest::GetTelemetry).await
        else {
            panic!("expected TelemetryReport");
        };
        assert_eq!(instances.len(), 2);
        assert!(budget.over_budget && budget.recommend_eco_mode);

        let DaemonResponse::WindowLayout { rects, .. } = orch
            .handle_request(DaemonRequest::ComputeLayout {
                preset: "2x2".into(),
                screen_width: 1920,
                screen_height: 1080,
                group: Some("Farm".into()),
            })
            .await
        else {
            panic!("expected WindowLayout");
        };
        assert_eq!(rects.len(), 2);
        assert_eq!(rects[1].x, 960);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn daemon_phase7_proportional_sync_sensors_and_virtual_display() {
        let (root, paths, orch) = make_phase7_orchestrator("p7b");
        let leader = InstanceConfig::new_default("Leader 1080p", "aosp-15-x86_64", 20);
        let mut follower = InstanceConfig::new_default("Follower 720p", "aosp-15-x86_64", 21);
        follower.display.width = 1280;
        follower.display.height = 720;
        orch.repo.save_instance(&leader).unwrap();
        orch.repo.save_instance(&follower).unwrap();

        let mock_leader = Arc::new(cosmodroid_guest_agent::MockAndroidSystem::with_defaults());
        let mock_follower = Arc::new(cosmodroid_guest_agent::MockAndroidSystem::with_defaults());
        let (stop_tx, stop_rx) = watch::channel(false);
        let t1 = spawn_mock_guest(
            paths.runtime_dir.join(format!("guest-{}.sock", leader.id)),
            Arc::clone(&mock_leader),
            stop_rx.clone(),
        );
        let t2 = spawn_mock_guest(
            paths
                .runtime_dir
                .join(format!("guest-{}.sock", follower.id)),
            Arc::clone(&mock_follower),
            stop_rx,
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        assert!(matches!(
            orch.handle_request(DaemonRequest::ConfigureSync {
                active: true,
                leader_id: leader.id.to_string(),
                follower_ids: vec![follower.id.to_string()],
                jitter_ms: 0,
                mirror_keyboard: true,
                mirror_touch: true,
                excluded_packages: Vec::new(),
            })
            .await,
            DaemonResponse::SyncStatus { status } if status.active
        ));

        assert_eq!(
            orch.handle_request(DaemonRequest::InjectTouchEvents {
                instance_id: leader.id.to_string(),
                events: vec![cosmodroid_proto::GuestTouchPoint {
                    slot: 0,
                    tracking_id: 1,
                    x_px: 960,
                    y_px: 540,
                    action: cosmodroid_proto::GuestTouchAction::Down,
                }],
            })
            .await,
            DaemonResponse::Ok
        );
        let mirrored = mock_follower.recorded_touch_events().await;
        assert_eq!((mirrored[0].x_px, mirrored[0].y_px), (640, 360));

        assert_eq!(
            orch.handle_request(DaemonRequest::SimulateBattery {
                instance_id: leader.id.to_string(),
                level_percent: 33,
                charging: false,
            })
            .await,
            DaemonResponse::Ok
        );
        assert_eq!(mock_leader.recorded_battery().await, (33, false));

        let DaemonResponse::SingleAppWindow { window } = orch
            .handle_request(DaemonRequest::OpenSingleAppWindow {
                instance_id: leader.id.to_string(),
                package_name: "org.fdroid.fdroid".into(),
                width: Some(1280),
                height: Some(720),
                dpi: Some(240),
                pin_shortcut: true,
            })
            .await
        else {
            panic!("expected SingleAppWindow");
        };
        assert!(std::path::Path::new(window.shortcut_path.as_deref().unwrap()).is_file());

        let _ = stop_tx.send(true);
        t1.await.unwrap().unwrap();
        t2.await.unwrap().unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }
}
