//! Pure, unit-testable UI state structures shared across all `libcosmic` views.

use std::collections::HashMap;
use std::path::PathBuf;

use cosmodroid_core::{DeviceProfile, GlobalConfig, ImageManifest, InstanceConfig, Orientation};
use cosmodroid_doctor::HostReport;
use cosmodroid_proto::{
    AppUpdateCheckInfo, AppUpdateInfo, HostMediaDevicesInfo, InstalledAppInfo, InstanceSummary,
    InstanceTelemetry, OverlaySummary, ResourceBudgetInfo, SnapshotSummary, StoreDetailsInfo,
    StoreSearchSummary, SyncStatusInfo,
};
use cosmodroid_store::{CompatibilityBadge, StoreAppDetails, StoreSource};
use cosmodroid_updater::{SetupStatus, inspect_setup_status, render_privileged_fix_script};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::display_bridge::TransportMode;
use crate::vnc_client::VncInputCommand;

/// Primary navigation sections displayed in the `libcosmic` `NavBar`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppSection {
    Library,
    Store,
    Instances,
    Settings,
}

impl AppSection {
    /// Returns all top-level sections in sidebar display order.
    pub const fn all() -> &'static [Self] {
        &[Self::Library, Self::Store, Self::Instances, Self::Settings]
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::Library => "Uygulamalarım",
            Self::Store => "Mağaza",
            Self::Instances => "Açık Uygulama",
            Self::Settings => "Ayarlar",
        }
    }

    pub const fn icon_name(self) -> &'static str {
        match self {
            Self::Library => "view-app-grid-symbolic",
            Self::Store => "system-software-install-symbolic",
            Self::Instances => "applications-games-symbolic",
            Self::Settings => "preferences-system-symbolic",
        }
    }
}

/// Context drawer pages sliding in from the right edge following COSMIC HIG.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ContextPage {
    #[default]
    About,
    QuickControls,
    CreateInstance,
    AppDetails,
    StoreAccount,
    KeymapperEditor,
    MultiInstanceManager,
    OnboardingWizard,
    Notifications,
}

/// Forwarded Android notification displayed in the COSMIC Notifications drawer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestNotificationUi {
    pub id: u64,
    pub package_name: String,
    pub app_label: String,
    pub title: String,
    pub body: String,
    pub received_at: String,
}

/// Top-level Store view tabs (`Keşfet` vs `Yüklü Uygulamalar`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StoreTab {
    #[default]
    Discover,
    Installed,
}

/// BlueStacks-style Store category chips (`Browse By Category`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StoreCategory {
    #[default]
    All,
    Action,
    RolePlaying,
    Strategy,
    Gamepad,
    RacingSports,
    Casual,
    OpenSource,
}

impl StoreCategory {
    /// Returns all category chips in horizontal display order.
    pub const fn all() -> &'static [Self] {
        &[
            Self::All,
            Self::Action,
            Self::RolePlaying,
            Self::Strategy,
            Self::Gamepad,
            Self::RacingSports,
            Self::Casual,
            Self::OpenSource,
        ]
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "Tümü",
            Self::Action => "Aksiyon",
            Self::RolePlaying => "Rol Yapma",
            Self::Strategy => "Strateji",
            Self::Gamepad => "Gamepad",
            Self::RacingSports => "Yarış / Spor",
            Self::Casual => "Günlük",
            Self::OpenSource => "Açık Kaynak",
        }
    }

    /// Classifies an application into a primary storefront category for chip filtering.
    pub fn classify(app: &StoreAppDetails) -> Self {
        let pkg = app.package_name.as_str();
        match pkg {
            "com.supercell.brawlstars"
            | "com.dts.freefiremax"
            | "com.activision.callofduty.shooter"
            | "com.tencent.ig" => Self::Action,
            "com.roblox.client" | "com.miHoYo.GenshinImpact" => Self::RolePlaying,
            "io.anuke.mindustry" | "com.supercell.clashofclans" | "com.supercell.clashroyale" => {
                Self::Strategy
            }
            "org.ppsspp.ppsspp" | "com.retroarch" => Self::Gamepad,
            "com.olzhas.carparking.multyplayer"
            | "com.firsttouchgames.dls7"
            | "org.supertuxkart.stk" => Self::RacingSports,
            "com.innersloth.spacemafia" | "com.kiloo.subwaysurf" => Self::Casual,
            _ if app.source == StoreSource::FDroid => Self::OpenSource,
            _ => Self::Casual,
        }
    }
}

/// Store upstream source filter tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StoreSourceFilter {
    #[default]
    All,
    GooglePlay,
    FDroid,
}

/// Store compatibility filter toggle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CompatFilter {
    #[default]
    All,
    PlayableOnly,
}

/// Live app download / `PackageInstaller` progress streamed from `cosmodroid-daemon`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallProgressUi {
    pub package_name: String,
    pub percent: u8,
    pub stage: String,
}

/// Google Play session status shown in the Store Account drawer and Settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlayAuthUiState {
    pub authenticated: bool,
    pub email: Option<String>,
    pub is_anonymous: bool,
    pub dispenser_url: Option<String>,
}

/// Connection health of the local `cosmodroid-daemon` Unix socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonConnectionState {
    Checking,
    Connected {
        daemon_version: String,
        uptime_secs: u64,
        running_instances: usize,
        installed_images: usize,
    },
    Offline(String),
}

/// Progress snapshot shown in the First-Launch Image Download banner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageDownloadProgressUi {
    pub image_id: String,
    pub artifact: String,
    pub percent: u8,
    pub status_text: String,
}

/// Open Android application tab displayed in the BlueStacks-style top tab strip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenAppTab {
    pub package_name: String,
    pub label: String,
}

/// State of the embedded Android app viewport & slim side control bar.
#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools)]
pub struct ViewportState {
    pub active_instance_id: Option<Uuid>,
    pub display_socket: Option<String>,
    pub dbus_socket_path: Option<PathBuf>,
    pub vnc_socket_path: Option<PathBuf>,
    pub vnc_connected: bool,
    pub vnc_resolution: Option<(u32, u32)>,
    pub vnc_frame: Option<(u32, u32, cosmic::widget::image::Handle)>,
    pub gpu_frame: Option<crate::cas_shader::GpuFrameData>,
    pub vnc_input_tx: Option<tokio::sync::mpsc::UnboundedSender<VncInputCommand>>,
    pub target_fps_atomic: std::sync::Arc<std::sync::atomic::AtomicU32>,
    pub replay_buffer: crate::media_capture::SharedReplayBuffer,
    pub saving_clip: bool,
    pub transport: TransportMode,
    pub orientation: Orientation,
    pub show_fps_hud: bool,
    pub show_keymap_overlay: bool,
    pub muted: bool,
    pub toolbar_collapsed: bool,
    pub fps: f32,
    pub frame_time_ms: f32,
    pub status_banner: String,
    pub boot_completed: bool,
    pub boot_started_at: Option<std::time::Instant>,
    pub reveal_raw_viewport: bool,
    pub active_app_package: Option<String>,
    pub active_app_label: Option<String>,
    pub pending_launch_package: Option<String>,
    pub playtime_ticks_unsaved: u32,
    pub last_app_launched_at: Option<std::time::Instant>,
    pub last_host_window_size: Option<(u32, u32)>,
    pub last_guest_resize_sent: Option<(u32, u32)>,
    pub last_resize_sent_at: Option<std::time::Instant>,
}

impl Default for ViewportState {
    fn default() -> Self {
        Self {
            active_instance_id: None,
            display_socket: None,
            dbus_socket_path: None,
            vnc_socket_path: None,
            vnc_connected: false,
            vnc_resolution: None,
            vnc_frame: None,
            gpu_frame: None,
            vnc_input_tx: None,
            target_fps_atomic: std::sync::Arc::new(std::sync::atomic::AtomicU32::new(60)),
            replay_buffer: std::sync::Arc::new(std::sync::Mutex::new(
                crate::media_capture::ReplayClipBuffer::default(),
            )),
            saving_clip: false,
            transport: TransportMode::Disconnected,
            orientation: Orientation::Landscape,
            show_fps_hud: false,
            show_keymap_overlay: false,
            muted: false,
            toolbar_collapsed: false,
            fps: 0.0,
            frame_time_ms: 0.0,
            status_banner: "Uygulamalarım rafından bir uygulama açın.".into(),
            boot_completed: false,
            boot_started_at: None,
            reveal_raw_viewport: false,
            active_app_package: None,
            active_app_label: None,
            pending_launch_package: None,
            playtime_ticks_unsaved: 0,
            last_app_launched_at: None,
            last_host_window_size: None,
            last_guest_resize_sent: None,
            last_resize_sent_at: None,
        }
    }
}

/// Draft form inputs for creating a new VM instance from the Context Drawer.
#[derive(Debug, Clone)]
pub struct CreateInstanceDraft {
    pub name: String,
    pub image_id: String,
    pub profile_index: usize,
    pub vcpus: u32,
    pub memory_mib: u32,
}

impl Default for CreateInstanceDraft {
    fn default() -> Self {
        Self {
            name: "Main Gaming".into(),
            image_id: cosmodroid_image::DEFAULT_IMAGE_ID.into(),
            profile_index: 0,
            vcpus: 4,
            memory_mib: 4096,
        }
    }
}

/// Client-side state for the visual COSMIC Keymapper Editor, `F2` live HUD, Wayland FPS lock,
/// Visual Macro Recorder, and Linux Gamepads.
#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools)]
pub struct KeymapperUiState {
    pub saved_profiles: Vec<cosmodroid_input::KeymapProfile>,
    pub active_profile: cosmodroid_input::KeymapProfile,
    pub package_input: String,
    pub new_binding_kind: usize,
    pub new_key_input: String,
    pub new_label_input: String,
    pub new_x_input: String,
    pub new_y_input: String,
    pub fps_pointer_locked: bool,
    pub wayland_fps_summary: String,
    pub gamepads: Vec<cosmodroid_input::GamepadDeviceInfo>,
    pub hud_edit_mode: bool,
    pub hud_selected_binding: Option<usize>,
    pub runtime_enabled: bool,
    pub macro_recorder: cosmodroid_input::MacroRecorder,
    pub macro_hotkey_draft: String,
    pub macro_label_draft: String,
    pub macro_loop_count: u8,
    pub macro_playing: bool,
    pub live_pressed_keys: std::collections::HashSet<String>,
}

impl Default for KeymapperUiState {
    fn default() -> Self {
        let default_pkg = "com.supercell.brawlstars".to_string();
        Self {
            saved_profiles: Vec::new(),
            active_profile: cosmodroid_input::KeymapProfile::fps_template(default_pkg.clone()),
            package_input: default_pkg,
            new_binding_kind: 0,
            new_key_input: "KeyE".into(),
            new_label_input: "Yetenek".into(),
            new_x_input: "0.78".into(),
            new_y_input: "0.72".into(),
            fps_pointer_locked: false,
            wayland_fps_summary: cosmodroid_input::probe_wayland_pointer_support().summary,
            gamepads: Vec::new(),
            hud_edit_mode: false,
            hud_selected_binding: None,
            runtime_enabled: true,
            macro_recorder: cosmodroid_input::MacroRecorder::default(),
            macro_hotkey_draft: "KeyM".into(),
            macro_label_draft: "Hızlı Kombo".into(),
            macro_loop_count: 1,
            macro_playing: false,
            live_pressed_keys: std::collections::HashSet::new(),
        }
    }
}

/// Client-side state backing the Phase 7 Multi-Instance Manager, Telemetry, Sync,
/// Snapshot, Virtual Sensor, and Single-App Window drawer.
#[derive(Debug, Clone)]
pub struct MultiInstanceUiState {
    pub telemetry: Vec<InstanceTelemetry>,
    pub budget: Option<ResourceBudgetInfo>,
    pub sync_status: SyncStatusInfo,
    pub sync_jitter_ms: u32,
    pub sync_selected_followers: Vec<Uuid>,
    pub snapshots: Vec<SnapshotSummary>,
    pub snapshot_name_draft: String,
    pub single_app_pkg_draft: String,
    pub layout_preview_text: Option<String>,
}

impl Default for MultiInstanceUiState {
    fn default() -> Self {
        Self {
            telemetry: Vec::new(),
            budget: None,
            sync_status: SyncStatusInfo {
                active: false,
                leader_id: None,
                follower_ids: Vec::new(),
                jitter_ms: 0,
                mirror_keyboard: true,
                mirror_touch: true,
                excluded_packages: Vec::new(),
            },
            sync_jitter_ms: 25,
            sync_selected_followers: Vec::new(),
            snapshots: Vec::new(),
            snapshot_name_draft: String::new(),
            single_app_pkg_draft: "org.fdroid.fdroid".into(),
            layout_preview_text: None,
        }
    }
}

/// Client-side state for the Phase 8 GitHub Self-Updater, Onboarding Wizard, Setup, and Bench.
#[derive(Debug, Clone)]
pub struct UpdaterUiState {
    pub github_repo_draft: String,
    pub checking: bool,
    pub applying: bool,
    pub latest_check: Option<AppUpdateCheckInfo>,
    pub last_applied_note: Option<String>,
    pub last_applied_version: Option<String>,
    pub last_applied_install_dir: Option<PathBuf>,
    pub last_notified_version: Option<String>,
    pub setup_status: SetupStatus,
    pub privileged_fix_preview: String,
    pub bench_running: bool,
    pub bench_markdown: Option<String>,
    pub onboarding_step: u8,
}

impl UpdaterUiState {
    /// Constructs initial Phase 8 UI state from the saved `github_repo` slug and live host probes.
    pub fn from_repo(github_repo: String) -> Self {
        let user = std::env::var("USER").unwrap_or_else(|_| "$USER".into());
        Self {
            github_repo_draft: github_repo,
            checking: false,
            applying: false,
            latest_check: None,
            last_applied_note: None,
            last_applied_version: None,
            last_applied_install_dir: None,
            last_notified_version: None,
            setup_status: inspect_setup_status(),
            privileged_fix_preview: render_privileged_fix_script(&user),
            bench_running: false,
            bench_markdown: None,
            onboarding_step: 0,
        }
    }
}

impl Default for UpdaterUiState {
    fn default() -> Self {
        Self::from_repo(GlobalConfig::default().github_repo)
    }
}

/// Complete client-side view model backing the `libcosmic` application.
#[allow(clippy::struct_excessive_bools)]
pub struct UiState {
    pub daemon: DaemonConnectionState,
    pub host_report: HostReport,
    pub global_config: GlobalConfig,
    pub installed_images: Vec<ImageManifest>,
    pub download_progress: Option<ImageDownloadProgressUi>,
    pub instances: Vec<InstanceConfig>,
    pub live_summaries: Vec<InstanceSummary>,
    pub device_profiles: Vec<DeviceProfile>,
    pub create_draft: CreateInstanceDraft,
    pub viewport: ViewportState,
    pub open_app_tabs: Vec<OpenAppTab>,
    pub dragging_file_over: bool,
    pub host_media: HostMediaDevicesInfo,
    pub notifications: Vec<GuestNotificationUi>,
    pub next_notification_id: u64,
    pub hibernating_engine: bool,
    pub library_query: String,
    pub auto_warm_attempted: bool,
    pub guest_apps_synced_for_boot: bool,
    pub store_tab: StoreTab,
    pub store_category: StoreCategory,
    pub store_hero_package: Option<String>,
    pub store_query: String,
    pub store_searching: bool,
    pub store_installing_pkg: Option<String>,
    pub install_progress: Option<InstallProgressUi>,
    pub store_source_filter: StoreSourceFilter,
    pub store_compat_filter: CompatFilter,
    pub store_live_results: Option<Vec<StoreAppDetails>>,
    pub store_featured: Vec<StoreAppDetails>,
    pub store_icon_paths: HashMap<String, PathBuf>,
    pub installed_guest_apps: Vec<InstalledAppInfo>,
    pub loading_guest_apps: bool,
    pub selected_app_details: Option<StoreDetailsInfo>,
    pub loading_app_details: bool,
    pub local_apk_path_input: String,
    pub available_updates: Vec<AppUpdateInfo>,
    pub checking_updates: bool,
    pub play_auth: PlayAuthUiState,
    pub dispenser_url_draft: String,
    pub play_email_draft: String,
    pub play_token_draft: String,
    pub play_gsf_id_draft: String,
    pub installed_overlays: Vec<OverlaySummary>,
    pub overlay_id_draft: String,
    pub overlay_source_draft: String,
    pub overlay_kind_index: usize,
    pub offline_bundle_path_draft: String,
    pub keymapper: KeymapperUiState,
    pub multi: MultiInstanceUiState,
    pub updater: UpdaterUiState,
    pub last_toast: Option<String>,
}

impl UiState {
    /// Returns whether the First-Launch Image Setup wizard banner should be shown.
    pub fn needs_first_launch_image(&self) -> bool {
        self.installed_images.is_empty()
    }

    /// Returns the connected daemon's version if it differs from this UI binary's version.
    pub fn stale_daemon_version(&self) -> Option<&str> {
        match &self.daemon {
            DaemonConnectionState::Connected { daemon_version, .. }
                if !daemon_version.is_empty() && daemon_version != cosmodroid_core::APP_VERSION =>
            {
                Some(daemon_version.as_str())
            }
            _ => None,
        }
    }

    /// Returns the runtime status string for an instance (`running`, `paused`, `stopped`).
    pub fn runtime_state_for(&self, id: Uuid) -> &str {
        let id_str = id.to_string();
        self.live_summaries
            .iter()
            .find(|s| s.id == id_str)
            .map_or("stopped", |s| s.state.as_str())
    }

    /// Returns the runtime status string for the currently active engine instance.
    pub fn active_runtime_state(&self) -> &str {
        self.viewport
            .active_instance_id
            .map_or("stopped", |id| self.runtime_state_for(id))
    }

    /// Returns whether the active Android engine has completed boot (`sys.boot_completed=1`).
    pub fn active_boot_completed(&self) -> bool {
        let Some(id) = self.viewport.active_instance_id else {
            return false;
        };
        let id_str = id.to_string();
        self.live_summaries
            .iter()
            .find(|s| s.id == id_str)
            .is_some_and(|s| s.boot_completed)
            || self.viewport.boot_completed
    }

    /// Returns whether the active Android engine has a saved 2-second Instant Resume RAM state.
    pub fn active_has_hibernate_state(&self) -> bool {
        let Some(id) = self.viewport.active_instance_id else {
            return false;
        };
        let id_str = id.to_string();
        self.live_summaries
            .iter()
            .find(|s| s.id == id_str)
            .is_some_and(|s| s.has_hibernate_state)
    }

    /// Records a newly forwarded Android notification at the top of the UI inbox (capped at 12).
    pub fn push_guest_notification(&mut self, package_name: String, title: String, body: String) {
        let app_label = self.app_label_for(&package_name);
        let id = self.next_notification_id;
        self.next_notification_id = self.next_notification_id.saturating_add(1);
        let received_at = chrono::Local::now().format("%H:%M").to_string();
        self.notifications.insert(
            0,
            GuestNotificationUi {
                id,
                package_name,
                app_label,
                title,
                body,
                received_at,
            },
        );
        self.notifications.truncate(12);
    }

    /// Returns the foreground Android package reported for the active engine instance, if known.
    pub fn active_foreground_package(&self) -> Option<&str> {
        let id_str = self.viewport.active_instance_id?.to_string();
        self.live_summaries
            .iter()
            .find(|s| s.id == id_str)
            .and_then(|s| s.foreground_package.as_deref())
    }

    /// Opens or focuses a BlueStacks-style tab for `package_name` (capping open tabs at 8).
    pub fn open_or_focus_app_tab(&mut self, package_name: &str, label: String) {
        if let Some(existing) = self
            .open_app_tabs
            .iter_mut()
            .find(|t| t.package_name == package_name)
        {
            if !label.is_empty() {
                existing.label = label;
            }
            return;
        }
        if self.open_app_tabs.len() >= 8 {
            let remove_idx = self
                .open_app_tabs
                .iter()
                .position(|t| {
                    self.viewport.active_app_package.as_deref() != Some(t.package_name.as_str())
                })
                .unwrap_or(0);
            self.open_app_tabs.remove(remove_idx);
        }
        self.open_app_tabs.push(OpenAppTab {
            package_name: package_name.to_string(),
            label,
        });
    }

    /// Closes an open app tab. If it was the active foreground app, selects the next remaining tab
    /// (returning its package name so the caller can bring it to front) or clears active app state.
    pub fn close_app_tab(&mut self, package_name: &str) -> Option<String> {
        self.open_app_tabs
            .retain(|t| t.package_name != package_name);
        if self.viewport.active_app_package.as_deref() == Some(package_name) {
            if let Some(next) = self.open_app_tabs.last().cloned() {
                self.viewport.active_app_package = Some(next.package_name.clone());
                self.viewport.active_app_label = Some(next.label);
                return Some(next.package_name);
            }
            self.viewport.active_app_package = None;
            self.viewport.active_app_label = None;
        }
        None
    }

    /// Computes optimal even guest display dimensions `(width, height, dpi)` matching the current
    /// host window size, collapsible toolbar width, and `Landscape`/`Portrait` orientation.
    #[must_use]
    pub fn compute_target_guest_geometry(&self) -> (u32, u32, u32) {
        let (win_w, win_h) = self.viewport.last_host_window_size.unwrap_or((1440, 860));
        let nav_chrome = if win_w >= 960 { 220 } else { 0 };
        let toolbar_chrome = if self.viewport.toolbar_collapsed {
            58
        } else {
            132
        };
        let avail_w = win_w
            .saturating_sub(nav_chrome + toolbar_chrome + 24)
            .clamp(480, 2560);
        let avail_h = win_h.saturating_sub(96).clamp(480, 1600);

        let (raw_w, raw_h) = match self.viewport.orientation {
            Orientation::Landscape => {
                if avail_w >= avail_h {
                    (avail_w, avail_h)
                } else {
                    (avail_h.max(avail_w), avail_w.min(avail_h).max(480))
                }
            }
            Orientation::Portrait => {
                let target_h = avail_h.clamp(800, 1920);
                let target_w = (target_h * 9 / 16).clamp(480, avail_w.min(1080));
                (target_w, target_h)
            }
        };

        let width = (raw_w.clamp(480, 2560)) & !1;
        let height = (raw_h.clamp(480, 2560)) & !1;
        let min_dim = width.min(height);
        let dpi = if min_dim >= 1080 {
            320
        } else if min_dim >= 800 {
            280
        } else {
            240
        };
        (width, height, dpi)
    }

    /// Returns `true` while the active Android VM is booting and raw GRUB/boot frames should be
    /// masked behind `CosmoDroid`'s native COSMIC launch splash.
    pub fn should_mask_boot_screen(&self) -> bool {
        if self.global_config.show_raw_boot_screen || self.viewport.reveal_raw_viewport {
            return false;
        }
        let st = self.active_runtime_state();
        let booting = matches!(st, "starting" | "running") && !self.active_boot_completed();
        booting || self.viewport.pending_launch_package.is_some()
    }

    /// Filters installed user apps by the `Ctrl+K` Library search box (`label` or `package_name`).
    pub fn filtered_installed_apps(&self) -> Vec<&InstalledAppInfo> {
        let q = self.library_query.trim().to_ascii_lowercase();
        self.installed_guest_apps
            .iter()
            .filter(|app| {
                q.is_empty()
                    || app.label.to_ascii_lowercase().contains(&q)
                    || app.package_name.to_ascii_lowercase().contains(&q)
            })
            .collect()
    }

    /// Returns up to 4 installed Android apps ordered by `global_config.recent_apps`.
    pub fn recent_installed_apps(&self) -> Vec<&InstalledAppInfo> {
        self.global_config
            .recent_apps
            .iter()
            .filter_map(|pkg| {
                self.installed_guest_apps
                    .iter()
                    .find(|app| app.package_name == *pkg)
            })
            .take(4)
            .collect()
    }

    /// Resolves a human-readable title for `package_name` from installed apps, store catalog, or tail.
    pub fn app_label_for(&self, package_name: &str) -> String {
        if let Some(app) = self
            .installed_guest_apps
            .iter()
            .find(|a| a.package_name == package_name)
        {
            return app.label.clone();
        }
        if let Some(app) = self
            .store_featured
            .iter()
            .find(|a| a.package_name == package_name)
        {
            return app.title.clone();
        }
        package_name
            .rsplit('.')
            .next()
            .unwrap_or(package_name)
            .to_string()
    }

    /// Looks up extracted PNG icon bytes for an installed guest app if available.
    pub fn app_icon_png_for(&self, package_name: &str) -> Option<&[u8]> {
        self.installed_guest_apps
            .iter()
            .find(|a| a.package_name == package_name)
            .and_then(|a| a.icon_png.as_deref())
    }

    /// Returns whether a package is already installed inside the active Android instance.
    pub fn is_guest_app_installed(&self, package_name: &str) -> bool {
        self.installed_guest_apps
            .iter()
            .any(|app| app.package_name == package_name)
    }

    /// Returns store items filtered by live search (or local query), source filter, category,
    /// and compatibility filter.
    pub fn filtered_store_apps(&self) -> Vec<&StoreAppDetails> {
        let q = self.store_query.trim().to_ascii_lowercase();
        let base: Vec<&StoreAppDetails> = if let Some(live) = &self.store_live_results {
            live.iter().collect()
        } else if q.is_empty() {
            self.store_featured.iter().collect()
        } else {
            self.store_featured
                .iter()
                .filter(|app| {
                    app.title.to_ascii_lowercase().contains(&q)
                        || app.package_name.to_ascii_lowercase().contains(&q)
                        || app.developer.to_ascii_lowercase().contains(&q)
                        || app.summary.to_ascii_lowercase().contains(&q)
                })
                .collect()
        };

        base.into_iter()
            .filter(|app| match self.store_source_filter {
                StoreSourceFilter::All => true,
                StoreSourceFilter::GooglePlay => app.source == StoreSource::GooglePlay,
                StoreSourceFilter::FDroid => app.source == StoreSource::FDroid,
            })
            .filter(|app| match self.store_category {
                StoreCategory::All => true,
                selected => StoreCategory::classify(app) == selected,
            })
            .filter(|app| match self.store_compat_filter {
                CompatFilter::All => true,
                CompatFilter::PlayableOnly => matches!(
                    app.compatibility,
                    CompatibilityBadge::Verified | CompatibilityBadge::Playable
                ),
            })
            .collect()
    }

    /// Selects the currently highlighted featured hero app for the BlueStacks-style Store banner.
    pub fn active_hero_app(&self) -> Option<&StoreAppDetails> {
        let filtered = self.filtered_store_apps();
        if let Some(pkg) = &self.store_hero_package
            && let Some(found) = filtered.iter().find(|a| a.package_name == *pkg)
        {
            return Some(*found);
        }
        filtered
            .first()
            .copied()
            .or_else(|| self.store_featured.first())
    }

    /// Converts a daemon IPC [`StoreSearchSummary`] into a UI-renderable [`StoreAppDetails`].
    pub fn store_summary_to_details(summary: StoreSearchSummary) -> StoreAppDetails {
        let source =
            StoreSource::from_source_hint(&summary.source).unwrap_or(StoreSource::GooglePlay);
        let compatibility = match summary.compatibility.as_str() {
            "verified" => CompatibilityBadge::Verified,
            "playable" => CompatibilityBadge::Playable,
            "requires_arm_translator" => CompatibilityBadge::RequiresArmTranslator,
            "blocked_by_anti_cheat" => CompatibilityBadge::BlockedByAntiCheat,
            _ => CompatibilityBadge::Unknown,
        };
        StoreAppDetails {
            package_name: summary.package_name,
            title: summary.title,
            developer: summary.developer,
            summary: summary.summary,
            description: String::new(),
            version_name: String::new(),
            version_code: 0,
            rating: summary.rating,
            icon_url: summary.icon_url,
            screenshot_urls: Vec::new(),
            download_size_bytes: None,
            available_abis: Vec::new(),
            source,
            compatibility,
        }
    }

    /// Curated BlueStacks-style featured games & 1-click F-Droid open-source applications.
    #[allow(clippy::too_many_lines)]
    pub fn placeholder_store_catalog() -> Vec<StoreAppDetails> {
        vec![
            StoreAppDetails {
                package_name: "com.aurora.store".into(),
                title: "Aurora Store".into(),
                developer: "Aurora OSS".into(),
                summary: "Açık kaynaklı Google Play istemcisi — hemen tek tıkla kurup Play oyunlarını indirin".into(),
                description: "F-Droid üzerinden Google girişi olmadan anında kurulur; Android içinden tüm Play Store kataloğuna erişim sağlar.".into(),
                version_name: "4.x".into(),
                version_code: 76,
                rating: Some(4.9),
                icon_url: None,
                screenshot_urls: Vec::new(),
                download_size_bytes: Some(12_000_000),
                available_abis: Vec::new(),
                source: StoreSource::FDroid,
                compatibility: CompatibilityBadge::Verified,
            },
            StoreAppDetails {
                package_name: "io.anuke.mindustry".into(),
                title: "Mindustry".into(),
                developer: "Anuken".into(),
                summary: "Otomasyon, fabrika kurma ve kule savunma strateji oyunu — hesap gerektirmez".into(),
                description: "F-Droid üzerinden tek tıkla kurulan tam sürüm açık kaynaklı strateji oyunu.".into(),
                version_name: "146".into(),
                version_code: 146,
                rating: Some(4.8),
                icon_url: None,
                screenshot_urls: Vec::new(),
                download_size_bytes: Some(68_000_000),
                available_abis: Vec::new(),
                source: StoreSource::FDroid,
                compatibility: CompatibilityBadge::Verified,
            },
            StoreAppDetails {
                package_name: "org.supertuxkart.stk".into(),
                title: "SuperTuxKart".into(),
                developer: "STK Team".into(),
                summary: "3B kart yarışı — klavye ve Gamepad destekli, hesap gerektirmez".into(),
                description: "VirGL/Vulkan donanım hızlandırmasıyla akıcı 3B kart yarışı.".into(),
                version_name: "1.4".into(),
                version_code: 140,
                rating: Some(4.7),
                icon_url: None,
                screenshot_urls: Vec::new(),
                download_size_bytes: Some(190_000_000),
                available_abis: Vec::new(),
                source: StoreSource::FDroid,
                compatibility: CompatibilityBadge::Verified,
            },
            StoreAppDetails {
                package_name: "org.ppsspp.ppsspp".into(),
                title: "PPSSPP".into(),
                developer: "Henrik Rydgård".into(),
                summary: "Yüksek çözünürlüklü PSP oyun emülatörü — tam Gamepad desteği".into(),
                description: "F-Droid üzerinden tek tıkla kurulur, gamepad ile anında oynanır.".into(),
                version_name: "1.18".into(),
                version_code: 1_180_000,
                rating: Some(4.8),
                icon_url: None,
                screenshot_urls: Vec::new(),
                download_size_bytes: Some(32_000_000),
                available_abis: Vec::new(),
                source: StoreSource::FDroid,
                compatibility: CompatibilityBadge::Verified,
            },
            StoreAppDetails {
                package_name: "com.retroarch".into(),
                title: "RetroArch".into(),
                developer: "Libretro".into(),
                summary: "Çoklu konsol retro oyun merkezi — tam Gamepad desteği".into(),
                description: "F-Droid üzerinden ücretsiz ve açık kaynak olarak tek tıkla kurulur.".into(),
                version_name: "1.19".into(),
                version_code: 119,
                rating: Some(4.7),
                icon_url: None,
                screenshot_urls: Vec::new(),
                download_size_bytes: Some(165_000_000),
                available_abis: Vec::new(),
                source: StoreSource::FDroid,
                compatibility: CompatibilityBadge::Verified,
            },
            StoreAppDetails {
                package_name: "org.videolan.vlc".into(),
                title: "VLC for Android".into(),
                developer: "Videolabs".into(),
                summary: "Açık kaynaklı, donanım hızlandırmalı medya oynatıcı".into(),
                description: "F-Droid üzerinden hesap gerektirmeden tek tıkla kurulabilir.".into(),
                version_name: "3.6".into(),
                version_code: 13_060_000,
                rating: Some(4.8),
                icon_url: None,
                screenshot_urls: Vec::new(),
                download_size_bytes: Some(45_000_000),
                available_abis: Vec::new(),
                source: StoreSource::FDroid,
                compatibility: CompatibilityBadge::Verified,
            },
            StoreAppDetails {
                package_name: "org.fdroid.fdroid".into(),
                title: "F-Droid".into(),
                developer: "F-Droid Team".into(),
                summary: "Özgür ve açık kaynaklı Android uygulama deposu".into(),
                description: "Google hesabı gerektirmeden binlerce açık kaynak uygulamayı kurun.".into(),
                version_name: "1.22".into(),
                version_code: 1_022_000,
                rating: Some(4.9),
                icon_url: None,
                screenshot_urls: Vec::new(),
                download_size_bytes: Some(14_000_000),
                available_abis: Vec::new(),
                source: StoreSource::FDroid,
                compatibility: CompatibilityBadge::Verified,
            },
            StoreAppDetails {
                package_name: "com.termux".into(),
                title: "Termux".into(),
                developer: "Termux".into(),
                summary: "Android için güçlü Linux terminal emülatörü".into(),
                description: "F-Droid üzerinden tek tıkla kurulan tam Linux kabuk ortamı.".into(),
                version_name: "0.118".into(),
                version_code: 118,
                rating: Some(4.8),
                icon_url: None,
                screenshot_urls: Vec::new(),
                download_size_bytes: Some(98_000_000),
                available_abis: Vec::new(),
                source: StoreSource::FDroid,
                compatibility: CompatibilityBadge::Verified,
            },
            StoreAppDetails {
                package_name: "com.innersloth.spacemafia".into(),
                title: "Among Us".into(),
                developer: "Innersloth LLC".into(),
                summary: "Ekip çalışması ve ihanet temalı çevrimiçi çok oyunculu parti oyunu".into(),
                description: "Google Play oturumu açarak veya Aurora Store üzerinden doğrudan kurabilirsiniz.".into(),
                version_name: "2025.x".into(),
                version_code: 202_500,
                rating: Some(4.5),
                icon_url: None,
                screenshot_urls: Vec::new(),
                download_size_bytes: Some(520_000_000),
                available_abis: Vec::new(),
                source: StoreSource::GooglePlay,
                compatibility: CompatibilityBadge::Playable,
            },
            StoreAppDetails {
                package_name: "com.roblox.client".into(),
                title: "Roblox".into(),
                developer: "Roblox Corporation".into(),
                summary: "Milyonlarca topluluk deneyimi ve çevrimiçi rol yapma dünyası".into(),
                description: "Klavye + fare keymapper desteğiyle masaüstünde rahat oynanış.".into(),
                version_name: "2.x".into(),
                version_code: 200_000,
                rating: Some(4.6),
                icon_url: None,
                screenshot_urls: Vec::new(),
                download_size_bytes: Some(180_000_000),
                available_abis: Vec::new(),
                source: StoreSource::GooglePlay,
                compatibility: CompatibilityBadge::Playable,
            },
            StoreAppDetails {
                package_name: "com.supercell.brawlstars".into(),
                title: "Brawl Stars".into(),
                developer: "Supercell".into(),
                summary: "Hızlı tempolu 3v3 çok oyunculu aksiyon oyunu".into(),
                description: "WASD + fare nişan alma keymapper profili ile masaüstünde akıcı deneyim.".into(),
                version_name: "59.x".into(),
                version_code: 59_000,
                rating: Some(4.5),
                icon_url: None,
                screenshot_urls: Vec::new(),
                download_size_bytes: Some(420_000_000),
                available_abis: Vec::new(),
                source: StoreSource::GooglePlay,
                compatibility: CompatibilityBadge::RequiresArmTranslator,
            },
            StoreAppDetails {
                package_name: "com.dts.freefiremax".into(),
                title: "Free Fire MAX".into(),
                developer: "Garena International".into(),
                summary: "Yüksek grafikli 50 kişilik Battle Royale nişancı oyunu".into(),
                description: "FPS fare kilidi (F1) ve WASD keymapper ile masaüstü kontrolü.".into(),
                version_name: "2.108".into(),
                version_code: 210_800,
                rating: Some(4.4),
                icon_url: None,
                screenshot_urls: Vec::new(),
                download_size_bytes: Some(610_000_000),
                available_abis: Vec::new(),
                source: StoreSource::GooglePlay,
                compatibility: CompatibilityBadge::RequiresArmTranslator,
            },
            StoreAppDetails {
                package_name: "com.olzhas.carparking.multyplayer".into(),
                title: "Car Parking Multiplayer".into(),
                developer: "olzhass".into(),
                summary: "Açık dünya çok oyunculu sürüş ve araç modifiye simülasyonu".into(),
                description: "Klavye direksiyon veya Gamepad ile akıcı sürüş deneyimi.".into(),
                version_name: "4.8".into(),
                version_code: 48_000,
                rating: Some(4.6),
                icon_url: None,
                screenshot_urls: Vec::new(),
                download_size_bytes: Some(950_000_000),
                available_abis: Vec::new(),
                source: StoreSource::GooglePlay,
                compatibility: CompatibilityBadge::Playable,
            },
            StoreAppDetails {
                package_name: "com.firsttouchgames.dls7".into(),
                title: "Dream League Soccer".into(),
                developer: "First Touch Games".into(),
                summary: "Kendi takımını kur, yönet ve gerçek zamanlı maçlara çık".into(),
                description: "Gamepad ve klavye profilleri ile akıcı futbol deneyimi.".into(),
                version_name: "12.x".into(),
                version_code: 120_000,
                rating: Some(4.5),
                icon_url: None,
                screenshot_urls: Vec::new(),
                download_size_bytes: Some(540_000_000),
                available_abis: Vec::new(),
                source: StoreSource::GooglePlay,
                compatibility: CompatibilityBadge::Playable,
            },
            StoreAppDetails {
                package_name: "com.kiloo.subwaysurf".into(),
                title: "Subway Surfers".into(),
                developer: "SYBO Games".into(),
                summary: "Klasik sonsuz koşu — yön tuşları ve fare kaydırma ile anında oynayın".into(),
                description: "Düşük sistem tüketimli, akıcı sonsuz koşu oyunu.".into(),
                version_name: "3.x".into(),
                version_code: 300_000,
                rating: Some(4.6),
                icon_url: None,
                screenshot_urls: Vec::new(),
                download_size_bytes: Some(160_000_000),
                available_abis: Vec::new(),
                source: StoreSource::GooglePlay,
                compatibility: CompatibilityBadge::Playable,
            },
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmodroid_core::{GpuBackend, HypervisorKind};
    use cosmodroid_doctor::ReadinessLevel;

    fn sample_state() -> UiState {
        UiState {
            daemon: DaemonConnectionState::Checking,
            host_report: HostReport {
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
            },
            global_config: GlobalConfig::default(),
            installed_images: Vec::new(),
            download_progress: None,
            instances: Vec::new(),
            live_summaries: Vec::new(),
            device_profiles: DeviceProfile::built_in_presets(),
            create_draft: CreateInstanceDraft::default(),
            viewport: ViewportState::default(),
            open_app_tabs: Vec::new(),
            dragging_file_over: false,
            host_media: HostMediaDevicesInfo {
                webcams: Vec::new(),
                audio_backend: "PipeWire".into(),
                microphone_available: true,
                tray_registered: false,
            },
            notifications: Vec::new(),
            next_notification_id: 1,
            hibernating_engine: false,
            library_query: String::new(),
            auto_warm_attempted: false,
            guest_apps_synced_for_boot: false,
            store_tab: StoreTab::Discover,
            store_category: StoreCategory::All,
            store_hero_package: None,
            store_query: String::new(),
            store_searching: false,
            store_installing_pkg: None,
            install_progress: None,
            store_source_filter: StoreSourceFilter::All,
            store_compat_filter: CompatFilter::All,
            store_live_results: None,
            store_featured: UiState::placeholder_store_catalog(),
            store_icon_paths: HashMap::new(),
            installed_guest_apps: Vec::new(),
            loading_guest_apps: false,
            selected_app_details: None,
            loading_app_details: false,
            local_apk_path_input: String::new(),
            available_updates: Vec::new(),
            checking_updates: false,
            play_auth: PlayAuthUiState::default(),
            dispenser_url_draft: String::new(),
            play_email_draft: String::new(),
            play_token_draft: String::new(),
            play_gsf_id_draft: String::new(),
            installed_overlays: Vec::new(),
            overlay_id_draft: String::new(),
            overlay_source_draft: String::new(),
            overlay_kind_index: 0,
            offline_bundle_path_draft: String::new(),
            keymapper: KeymapperUiState::default(),
            multi: MultiInstanceUiState::default(),
            updater: UpdaterUiState::default(),
            last_toast: None,
        }
    }

    #[test]
    fn first_launch_wizard_triggers_when_no_images_installed() {
        let state = sample_state();
        assert!(state.needs_first_launch_image());
    }

    #[test]
    fn store_search_and_source_compat_filters_narrow_results() {
        let mut state = sample_state();
        state.store_source_filter = StoreSourceFilter::FDroid;
        state.store_compat_filter = CompatFilter::PlayableOnly;
        let results = state.filtered_store_apps();
        assert!(results.len() >= 5);
        assert!(results.iter().all(|a| a.source == StoreSource::FDroid));

        state.store_source_filter = StoreSourceFilter::All;
        state.store_compat_filter = CompatFilter::All;
        state.store_category = StoreCategory::Gamepad;
        let gamepad = state.filtered_store_apps();
        assert!(
            gamepad
                .iter()
                .any(|a| a.package_name == "org.ppsspp.ppsspp")
        );

        state.store_category = StoreCategory::All;
        state.store_query = "brawl".into();
        let brawl = state.filtered_store_apps();
        assert_eq!(brawl.len(), 1);
        assert_eq!(brawl[0].package_name, "com.supercell.brawlstars");
    }

    #[test]
    fn converts_daemon_store_summary_into_ui_details() {
        let summary = StoreSearchSummary {
            package_name: "org.videolan.vlc".into(),
            title: "VLC".into(),
            developer: "Videolabs".into(),
            summary: "Media player".into(),
            rating: Some(4.8),
            icon_url: None,
            cached_icon_path: None,
            source: "f_droid".into(),
            compatibility: "verified".into(),
        };
        let detail = UiState::store_summary_to_details(summary);
        assert_eq!(detail.source, StoreSource::FDroid);
        assert_eq!(detail.compatibility, CompatibilityBadge::Verified);
        assert_eq!(detail.summary, "Media player");
    }

    #[test]
    fn masks_boot_screen_until_boot_completed_or_revealed() {
        let mut state = sample_state();
        let inst = cosmodroid_core::InstanceConfig::new_default("Engine", "bliss-16", 10);
        let id = inst.id;
        state.viewport.active_instance_id = Some(id);
        state.live_summaries.push(InstanceSummary {
            id: id.to_string(),
            name: "Engine".into(),
            image_id: "bliss-16".into(),
            state: "running".into(),
            gpu_backend: "Venus".into(),
            vsock_cid: 10,
            display_width: 1920,
            display_height: 1080,
            hypervisor: "qemu".into(),
            vcpus: 4,
            memory_mib: 4096,
            fps_limit: 60,
            group: None,
            eco_mode_enabled: false,
            eco_target_fps: 15,
            boot_completed: false,
            foreground_package: None,
            has_hibernate_state: false,
            enable_microphone: true,
            webcam_device: None,
        });
        assert!(state.should_mask_boot_screen());

        state.viewport.reveal_raw_viewport = true;
        assert!(!state.should_mask_boot_screen());

        state.viewport.reveal_raw_viewport = false;
        state.live_summaries[0].boot_completed = true;
        assert!(!state.should_mask_boot_screen());
    }

    #[test]
    fn filters_library_and_orders_recent_installed_apps() {
        let mut state = sample_state();
        state.installed_guest_apps = vec![
            InstalledAppInfo {
                package_name: "org.videolan.vlc".into(),
                label: "VLC for Android".into(),
                version_name: String::new(),
                version_code: 0,
                is_system_app: false,
                icon_png: None,
            },
            InstalledAppInfo {
                package_name: "com.aurora.store".into(),
                label: "Aurora Store".into(),
                version_name: String::new(),
                version_code: 0,
                is_system_app: false,
                icon_png: None,
            },
        ];
        state.global_config.record_app_launch("com.aurora.store");
        let recent = state.recent_installed_apps();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].package_name, "com.aurora.store");

        state.library_query = "vlc".into();
        let filtered = state.filtered_installed_apps();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].package_name, "org.videolan.vlc");
    }

    #[test]
    fn manages_open_app_tabs_and_focus_fallback() {
        let mut state = sample_state();
        state.open_or_focus_app_tab("org.videolan.vlc", "VLC".into());
        state.open_or_focus_app_tab("com.aurora.store", "Aurora".into());
        state.open_or_focus_app_tab("org.videolan.vlc", "VLC Player".into());
        assert_eq!(state.open_app_tabs.len(), 2);
        assert_eq!(state.open_app_tabs[0].label, "VLC Player");

        state.viewport.active_app_package = Some("com.aurora.store".into());
        let next = state.close_app_tab("com.aurora.store");
        assert_eq!(next.as_deref(), Some("org.videolan.vlc"));
        assert_eq!(
            state.viewport.active_app_package.as_deref(),
            Some("org.videolan.vlc")
        );

        let none_left = state.close_app_tab("org.videolan.vlc");
        assert!(none_left.is_none());
        assert_eq!(state.open_app_tabs.len(), 0);
        assert!(state.viewport.active_app_package.is_none());
    }

    #[test]
    fn computes_even_guest_display_geometry_for_landscape_and_portrait() {
        let mut state = sample_state();
        state.viewport.last_host_window_size = Some((1920, 1080));
        state.viewport.orientation = Orientation::Landscape;
        let (lw, lh, ldpi) = state.compute_target_guest_geometry();
        assert_eq!(lw % 2, 0);
        assert_eq!(lh % 2, 0);
        assert!(lw > lh);
        assert!((240..=320).contains(&ldpi));

        state.viewport.orientation = Orientation::Portrait;
        let (pw, ph, _pdpi) = state.compute_target_guest_geometry();
        assert_eq!(pw % 2, 0);
        assert_eq!(ph % 2, 0);
        assert!(ph > pw);
    }

    #[test]
    fn records_and_caps_guest_notifications_newest_first() {
        let mut state = sample_state();
        for i in 0..15 {
            state.push_guest_notification(
                "com.whatsapp".into(),
                format!("Mesaj {i}"),
                "Selam".into(),
            );
        }
        assert_eq!(state.notifications.len(), 12);
        assert_eq!(state.notifications[0].title, "Mesaj 14");
        assert_eq!(state.notifications[11].title, "Mesaj 3");
    }
}
