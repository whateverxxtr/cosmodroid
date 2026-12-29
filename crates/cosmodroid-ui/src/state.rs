//! Pure, unit-testable UI state structures shared across all `libcosmic` views.

use std::collections::HashMap;
use std::path::PathBuf;

use cosmodroid_core::{DeviceProfile, GlobalConfig, ImageManifest, InstanceConfig, Orientation};
use cosmodroid_doctor::HostReport;
use cosmodroid_proto::{
    AppUpdateCheckInfo, AppUpdateInfo, InstalledAppInfo, InstanceSummary, InstanceTelemetry,
    OverlaySummary, ResourceBudgetInfo, SnapshotSummary, StoreDetailsInfo, StoreSearchSummary,
    SyncStatusInfo,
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
            Self::Library => "Kütüphane",
            Self::Store => "Mağaza",
            Self::Instances => "Örnekler & Ekran",
            Self::Settings => "Ayarlar & Sistem",
        }
    }

    pub const fn icon_name(self) -> &'static str {
        match self {
            Self::Library => "view-app-grid-symbolic",
            Self::Store => "system-software-install-symbolic",
            Self::Instances => "computer-symbolic",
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

/// State of the embedded BlueStacks-style Android viewport & side control bar.
#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools)]
pub struct ViewportState {
    pub active_instance_id: Option<Uuid>,
    pub display_socket: Option<String>,
    pub vnc_socket_path: Option<PathBuf>,
    pub vnc_connected: bool,
    pub vnc_resolution: Option<(u32, u32)>,
    pub vnc_frame: Option<(u32, u32, cosmic::widget::image::Handle)>,
    pub vnc_input_tx: Option<tokio::sync::mpsc::UnboundedSender<VncInputCommand>>,
    pub transport: TransportMode,
    pub orientation: Orientation,
    pub show_fps_hud: bool,
    pub show_keymap_overlay: bool,
    pub muted: bool,
    pub fps: f32,
    pub frame_time_ms: f32,
    pub status_banner: String,
}

impl Default for ViewportState {
    fn default() -> Self {
        Self {
            active_instance_id: None,
            display_socket: None,
            vnc_socket_path: None,
            vnc_connected: false,
            vnc_resolution: None,
            vnc_frame: None,
            vnc_input_tx: None,
            transport: TransportMode::Disconnected,
            orientation: Orientation::Landscape,
            show_fps_hud: true,
            show_keymap_overlay: false,
            muted: false,
            fps: 0.0,
            frame_time_ms: 0.0,
            status_banner: "Başlatılmış bir Android örneği seçin veya yeni örnek oluşturun.".into(),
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

/// Client-side state for the visual COSMIC Keymapper Editor, Wayland FPS lock, and Gamepads.
#[derive(Debug, Clone)]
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
}
