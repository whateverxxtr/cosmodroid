//! Host UI (`libcosmic`) & CLI <-> Orchestrator Daemon IPC protocol over Unix domain sockets.
//!
//! Uses the same length-prefixed `MessagePack` framing as the `virtio-vsock` guest link
//! (`write_typed_frame` / `read_typed_frame`), keeping host-side UI and CLI completely
//! decoupled from hypervisor implementation details.

use serde::{Deserialize, Serialize};

use crate::messages::{GuestTouchPoint, InstalledAppInfo};

/// Current UI/CLI <-> Daemon IPC protocol version.
pub const DAEMON_PROTOCOL_VERSION: u32 = 1;

/// Top-level framed envelope for Unix-socket communication with `cosmodroid-daemon`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DaemonEnvelope {
    /// Request/response correlation ID (`0` for unsolicited streaming events).
    pub id: u64,
    pub payload: DaemonPayload,
}

/// Discriminated union for UI/CLI <-> Daemon traffic.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum DaemonPayload {
    Request(DaemonRequest),
    Response(DaemonResponse),
    Event(DaemonEvent),
}

/// Compact runtime summary of a configured Android VM instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct InstanceSummary {
    pub id: String,
    pub name: String,
    pub image_id: String,
    pub state: String,
    pub gpu_backend: String,
    pub vsock_cid: u32,
    pub display_width: u32,
    pub display_height: u32,
    #[serde(default)]
    pub hypervisor: String,
    #[serde(default)]
    pub vcpus: u32,
    #[serde(default)]
    pub memory_mib: u32,
    #[serde(default)]
    pub fps_limit: u32,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub eco_mode_enabled: bool,
    #[serde(default)]
    pub eco_target_fps: u32,
    #[serde(default)]
    pub boot_completed: bool,
    #[serde(default)]
    pub foreground_package: Option<String>,
    #[serde(default)]
    pub has_hibernate_state: bool,
    #[serde(default)]
    pub enable_microphone: bool,
    #[serde(default)]
    pub webcam_device: Option<String>,
}

/// Detected host Linux V4L2 / USB webcam candidate for Android camera passthrough.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostWebcamInfo {
    pub device_path: String,
    pub name: String,
    pub usb_id: Option<String>,
    pub vendor_id: Option<u16>,
    pub product_id: Option<u16>,
}

/// Summary of host audio, microphone, webcam, and desktop tray bridge status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostMediaDevicesInfo {
    pub webcams: Vec<HostWebcamInfo>,
    pub audio_backend: String,
    pub microphone_available: bool,
    pub tray_registered: bool,
}

/// Compact search result card returned to the COSMIC Store UI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoreSearchSummary {
    pub package_name: String,
    pub title: String,
    pub developer: String,
    #[serde(default)]
    pub summary: String,
    pub rating: Option<f32>,
    pub icon_url: Option<String>,
    #[serde(default)]
    pub cached_icon_path: Option<String>,
    pub source: String,
    pub compatibility: String,
}

/// Rich store metadata shown inside the COSMIC app details drawer and CLI `store details`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoreDetailsInfo {
    pub package_name: String,
    pub title: String,
    pub developer: String,
    pub summary: String,
    pub description: String,
    pub version_name: String,
    pub version_code: i64,
    pub rating: Option<f32>,
    pub icon_url: Option<String>,
    pub cached_icon_path: Option<String>,
    pub screenshot_urls: Vec<String>,
    pub download_size_bytes: Option<u64>,
    pub available_abis: Vec<String>,
    pub source: String,
    pub compatibility: String,
    pub compatibility_note: Option<String>,
    pub recommended_gpu: Option<String>,
}

/// Available upgrade reported when comparing guest apps against upstream stores.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppUpdateInfo {
    pub package_name: String,
    pub title: String,
    pub installed_version_code: i64,
    pub available_version_code: i64,
    pub available_version_name: String,
    pub source: String,
}

/// Summary of an installed read-only modular `EROFS` overlay (`microG`, ARM translator, etc.).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverlaySummary {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub version: String,
    pub description: String,
    pub size_bytes: u64,
    pub enabled: bool,
    #[serde(default)]
    pub min_api: Option<u32>,
    #[serde(default)]
    pub max_api: Option<u32>,
}

/// Summary of an available incremental update for a locally installed Android `EROFS` image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageUpdateSummary {
    pub image_id: String,
    pub installed_version: String,
    pub available_version: String,
    pub channel: String,
    pub changed_artifacts: Vec<String>,
    pub incremental_download_bytes: u64,
}

/// Summary of a saved per-package `.ron` keymapper profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeymapSummary {
    pub package_name: String,
    pub profile_name: String,
    pub binding_count: usize,
    pub gamepad_mode: String,
}

/// Connected Linux gamepad discovered from `/sys/class/input/js*`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GamepadInfo {
    pub id: String,
    pub name: String,
    pub device_path: String,
    pub layout: String,
    pub vendor_id: Option<u16>,
    pub product_id: Option<u16>,
}

/// Live per-instance CPU, RAM (RSS), FPS cap, and Eco-Mode telemetry sample.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceTelemetry {
    pub instance_id: String,
    pub name: String,
    pub state: String,
    pub hypervisor: String,
    pub pid: Option<u32>,
    pub allocated_ram_mib: u32,
    pub rss_mib: u64,
    pub cpu_percent: u8,
    pub thread_count: u32,
    pub effective_fps_cap: u32,
    pub eco_mode_enabled: bool,
}

/// Host memory utilization and OOM Guard warning state across all running instances.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceBudgetInfo {
    pub host_total_ram_mib: u64,
    pub allocated_ram_mib: u64,
    pub active_rss_mib: u64,
    pub running_instances: usize,
    pub utilization_percent: u8,
    pub warn_threshold_percent: u8,
    pub over_budget: bool,
    pub recommend_eco_mode: bool,
}

/// Named per-instance `userdata` disk snapshot entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotSummary {
    pub name: String,
    pub created_at: String,
    pub size_bytes: u64,
    pub description: String,
}

/// Active Multi-Instance Sync session state reported by the daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncStatusInfo {
    pub active: bool,
    pub leader_id: Option<String>,
    pub follower_ids: Vec<String>,
    pub jitter_ms: u32,
    pub mirror_keyboard: bool,
    pub mirror_touch: bool,
    pub excluded_packages: Vec<String>,
}

/// Computed auto-arrange window rectangle for a multi-instance tiling preset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowRectInfo {
    pub instance_id: String,
    pub name: String,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Active single-app standalone `VirtualDisplay` session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SingleAppWindowInfo {
    pub instance_id: String,
    pub display_id: u32,
    pub package_name: String,
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
    pub shortcut_path: Option<String>,
}

/// Summary of checking GitHub Releases for a newer `CosmoDroid` version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppUpdateCheckInfo {
    pub github_repo: String,
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub flatpak_sandbox: bool,
    pub release_tag: Option<String>,
    pub release_name: Option<String>,
    pub release_notes: Option<String>,
    pub html_url: Option<String>,
    pub asset_name: Option<String>,
    pub asset_size_bytes: Option<u64>,
    pub checksums_available: bool,
}

/// Summary of atomically applying a GitHub Release self-update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppUpdateAppliedInfo {
    pub installed_version: String,
    pub install_dir: String,
    pub updated_binaries: Vec<String>,
    pub asset_sha256: String,
    pub signature_verified: bool,
}

/// Summary of an exported privacy-redacted diagnostic support bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupportBundleInfo {
    pub output_path: String,
    pub file_count: usize,
    pub size_bytes: u64,
    pub excluded_secrets: Vec<String>,
}

/// Requests sent from the `libcosmic` UI or `cosmodroid` CLI to the local daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "snake_case")]
pub enum DaemonRequest {
    Handshake {
        client_name: String,
        protocol_version: u32,
    },
    GetDaemonStatus,
    ListInstances,
    CreateInstance {
        name: String,
        image_id: String,
        device_profile_id: String,
    },
    CloneInstance {
        source_id: String,
        new_name: String,
    },
    ResetInstance {
        instance_id: String,
    },
    SetInstanceOverlayDisabled {
        instance_id: String,
        overlay_id: String,
        disabled: bool,
    },
    DeleteInstance {
        instance_id: String,
    },
    StartInstance {
        instance_id: String,
    },
    StopInstance {
        instance_id: String,
    },
    PauseInstance {
        instance_id: String,
    },
    ResumeInstance {
        instance_id: String,
    },
    DownloadImage {
        image_id: String,
    },
    CheckImageUpdates {
        channel: Option<String>,
    },
    RemoveImage {
        image_id: String,
    },
    PruneImages,
    ImportOfflineImage {
        bundle_dir: String,
    },
    ExportOfflineImage {
        image_id: String,
        out_dir: String,
        compress_zstd: bool,
    },
    ListOverlays,
    InstallOverlay {
        id: String,
        name: String,
        kind: String,
        version: String,
        description: String,
        source_path_or_url: String,
        expected_sha256: Option<String>,
        #[serde(default)]
        min_api: Option<u32>,
        #[serde(default)]
        max_api: Option<u32>,
    },
    SetOverlayEnabled {
        id: String,
        enabled: bool,
    },
    RemoveOverlay {
        id: String,
    },
    ListKeymapProfiles,
    GetKeymapProfile {
        package_name: String,
    },
    SaveKeymapProfile {
        profile_ron: String,
    },
    DeleteKeymapProfile {
        package_name: String,
    },
    ListGamepads,
    InjectTouchEvents {
        instance_id: String,
        events: Vec<GuestTouchPoint>,
    },
    NotifyForegroundPackage {
        instance_id: String,
        package_name: String,
    },
    SearchStore {
        query: String,
        limit: usize,
    },
    GetStoreDetails {
        package_name: String,
        source: String,
    },
    CheckAppUpdates {
        instance_id: String,
    },
    InstallApp {
        instance_id: String,
        package_name: String,
        source: String,
    },
    InstallLocalApk {
        instance_id: String,
        package_name: String,
        apk_paths: Vec<String>,
        grant_permissions: bool,
    },
    UninstallApp {
        instance_id: String,
        package_name: String,
    },
    ListGuestApps {
        instance_id: String,
        include_system: bool,
    },
    LaunchApp {
        instance_id: String,
        package_name: String,
        single_window: bool,
    },
    StopApp {
        instance_id: String,
        package_name: String,
    },
    InjectKeyEvent {
        instance_id: String,
        keycode: u32,
    },
    SetGuestClipboard {
        instance_id: String,
        text: String,
    },
    ResizeGuestDisplay {
        instance_id: String,
        width: u32,
        height: u32,
        dpi: u32,
    },
    InputGuestText {
        instance_id: String,
        text: String,
    },
    PushFileToGuest {
        instance_id: String,
        host_path: String,
    },
    HibernateInstance {
        instance_id: String,
    },
    ClearHibernateState {
        instance_id: String,
    },
    SetGuestAudioMute {
        instance_id: String,
        muted: bool,
    },
    ListHostMediaDevices,
    SetInstanceMediaDevices {
        instance_id: String,
        enable_audio: bool,
        enable_microphone: bool,
        webcam_device: Option<String>,
    },
    GetPlayAuthStatus,
    AuthenticatePlayAnonymous {
        dispenser_url: Option<String>,
    },
    SetPlaySession {
        email: String,
        auth_token: String,
        gsf_id: String,
    },
    ClearPlaySession,
    UpdateInstanceConfig {
        instance_id: String,
        vcpus: Option<u32>,
        memory_mib: Option<u32>,
        fps_limit: Option<u32>,
        display_width: Option<u32>,
        display_height: Option<u32>,
        display_dpi: Option<u32>,
        device_profile_id: Option<String>,
        gpu_backend: Option<String>,
        hypervisor: Option<String>,
        group: Option<Option<String>>,
    },
    SetEcoMode {
        instance_id: String,
        enabled: bool,
        target_fps: Option<u32>,
        mute_audio: Option<bool>,
        policy: Option<String>,
    },
    SetAllEcoMode {
        enabled: bool,
        group: Option<String>,
        target_fps: Option<u32>,
    },
    BatchGroupAction {
        group: String,
        action: String,
        stagger_delay_secs: Option<u64>,
    },
    GetTelemetry,
    GetSyncStatus,
    ConfigureSync {
        active: bool,
        leader_id: String,
        follower_ids: Vec<String>,
        jitter_ms: u32,
        mirror_keyboard: bool,
        mirror_touch: bool,
        excluded_packages: Vec<String>,
    },
    StopSync,
    CreateSnapshot {
        instance_id: String,
        name: String,
        description: String,
    },
    ListSnapshots {
        instance_id: String,
    },
    RestoreSnapshot {
        instance_id: String,
        name: String,
    },
    DeleteSnapshot {
        instance_id: String,
        name: String,
    },
    SimulateLocation {
        instance_id: String,
        latitude_e6: i32,
        longitude_e6: i32,
        altitude_m: i32,
    },
    SimulateBattery {
        instance_id: String,
        level_percent: u8,
        charging: bool,
    },
    SetAirplaneMode {
        instance_id: String,
        enabled: bool,
    },
    OpenSingleAppWindow {
        instance_id: String,
        package_name: String,
        width: Option<u32>,
        height: Option<u32>,
        dpi: Option<u32>,
        pin_shortcut: bool,
    },
    CloseSingleAppWindow {
        instance_id: String,
        display_id: u32,
    },
    ComputeLayout {
        preset: String,
        screen_width: u32,
        screen_height: u32,
        group: Option<String>,
    },
    CheckSelfUpdate {
        repo_override: Option<String>,
        include_prereleases: bool,
    },
    ApplySelfUpdate {
        repo_override: Option<String>,
        include_prereleases: bool,
        force: bool,
    },
    ExportSupportBundle {
        output_path: Option<String>,
    },
    /// Injects a single tap (`x2 = None`) or timed swipe (`x2 = Some(...)`) into the guest over ADB.
    InjectGuestGesture {
        instance_id: String,
        x1: u32,
        y1: u32,
        x2: Option<u32>,
        y2: Option<u32>,
        duration_ms: u32,
    },
    /// Captures a PNG screenshot directly from the guest via `adb exec-out screencap -p` as fallback.
    CaptureScreenshot {
        instance_id: String,
        output_path: String,
    },
    SubscribeEvents,
}

/// Replies returned by `cosmodroid-daemon`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", content = "data", rename_all = "snake_case")]
pub enum DaemonResponse {
    HandshakeAck {
        daemon_version: String,
        protocol_version: u32,
    },
    DaemonStatus {
        uptime_secs: u64,
        running_instances: usize,
        installed_images: usize,
    },
    Instances {
        items: Vec<InstanceSummary>,
    },
    InstanceCreated {
        summary: InstanceSummary,
    },
    InstanceUpdated {
        summary: InstanceSummary,
    },
    InstanceDisplayReady {
        instance_id: String,
        /// D-Bus / `DMA-BUF` socket address that `libcosmic` attaches to for zero-copy rendering.
        display_socket: String,
    },
    GuestApps {
        apps: Vec<InstalledAppInfo>,
    },
    GuestFilePushed {
        guest_path: String,
    },
    StoreResults {
        items: Vec<StoreSearchSummary>,
    },
    StoreDetails {
        details: Box<StoreDetailsInfo>,
    },
    AppUpdates {
        updates: Vec<AppUpdateInfo>,
    },
    PlayAuthStatus {
        authenticated: bool,
        email: Option<String>,
        is_anonymous: bool,
        dispenser_url: Option<String>,
    },
    Overlays {
        items: Vec<OverlaySummary>,
    },
    ImageUpdates {
        updates: Vec<ImageUpdateSummary>,
    },
    PrunedImages {
        removed_ids: Vec<String>,
    },
    KeymapProfiles {
        items: Vec<KeymapSummary>,
    },
    KeymapProfileRon {
        package_name: String,
        profile_ron: String,
    },
    Gamepads {
        items: Vec<GamepadInfo>,
    },
    ActiveKeymapChanged {
        package_name: String,
        profile_name: Option<String>,
    },
    BatchResult {
        group: String,
        action: String,
        succeeded: Vec<String>,
        failed: Vec<String>,
    },
    TelemetryReport {
        instances: Vec<InstanceTelemetry>,
        budget: ResourceBudgetInfo,
    },
    SyncStatus {
        status: SyncStatusInfo,
    },
    Snapshots {
        items: Vec<SnapshotSummary>,
    },
    SnapshotCreated {
        snapshot: SnapshotSummary,
    },
    SingleAppWindow {
        window: SingleAppWindowInfo,
    },
    WindowLayout {
        preset: String,
        rects: Vec<WindowRectInfo>,
    },
    SelfUpdateCheck {
        info: Box<AppUpdateCheckInfo>,
    },
    SelfUpdateApplied {
        outcome: AppUpdateAppliedInfo,
    },
    SupportBundleExported {
        summary: SupportBundleInfo,
    },
    HibernateResult {
        instance_id: String,
        mode: String,
        message: String,
    },
    HostMediaDevices {
        info: HostMediaDevicesInfo,
    },
    MediaCaptured {
        path: String,
        bytes: u64,
    },
    Ok,
    Error {
        code: String,
        message: String,
    },
}

/// Real-time progress and lifecycle events streamed from the daemon to subscribed UI clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
pub enum DaemonEvent {
    InstanceStateChanged {
        instance_id: String,
        state: String,
    },
    ImageDownloadProgress {
        image_id: String,
        artifact: String,
        downloaded_bytes: u64,
        total_bytes: u64,
    },
    AppInstallProgress {
        instance_id: String,
        package_name: String,
        percent: u8,
        stage: String,
    },
    AndroidNotification {
        instance_id: String,
        package_name: String,
        title: String,
        body: String,
    },
    NotificationActionClicked {
        instance_id: String,
        package_name: String,
    },
    ForegroundPackageChanged {
        instance_id: String,
        package_name: String,
    },
    EcoModeChanged {
        instance_id: String,
        enabled: bool,
        target_fps: u32,
    },
    ResourceBudgetWarning {
        utilization_percent: u8,
        allocated_ram_mib: u64,
        host_total_ram_mib: u64,
    },
    AppUpdateAvailable {
        current_version: String,
        latest_version: String,
        html_url: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framing::{read_typed_frame, write_typed_frame};

    #[tokio::test]
    async fn daemon_ipc_round_trips_over_duplex() {
        let (mut ui, mut daemon) = tokio::io::duplex(4096);

        let req = DaemonEnvelope {
            id: 7,
            payload: DaemonPayload::Request(DaemonRequest::InstallApp {
                instance_id: "inst-1".into(),
                package_name: "com.example.game".into(),
                source: "google_play".into(),
            }),
        };

        write_typed_frame(&mut ui, &req).await.unwrap();
        let received: DaemonEnvelope = read_typed_frame(&mut daemon).await.unwrap();
        assert_eq!(req, received);

        let evt = DaemonEnvelope {
            id: 0,
            payload: DaemonPayload::Event(DaemonEvent::ImageDownloadProgress {
                image_id: "aosp-15".into(),
                artifact: "system.erofs.zst".into(),
                downloaded_bytes: 512_000_000,
                total_bytes: 950_000_000,
            }),
        };

        write_typed_frame(&mut daemon, &evt).await.unwrap();
        let ui_evt: DaemonEnvelope = read_typed_frame(&mut ui).await.unwrap();
        assert_eq!(evt, ui_evt);
    }
}
