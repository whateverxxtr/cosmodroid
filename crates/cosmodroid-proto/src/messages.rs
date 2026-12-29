//! RPC message definitions exchanged between the Linux host daemon and the Android guest agent.

use serde::{Deserialize, Serialize};

/// Top-level framed envelope carrying a correlation ID and typed payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    /// Monotonically increasing request/response correlation ID (0 for unsolicited events).
    pub id: u64,
    pub payload: Payload,
}

/// Discriminated union of RPC traffic directions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum Payload {
    Request(GuestRequest),
    Response(GuestResponse),
    Event(GuestEvent),
}

/// Kind of artifact included in a multi-part Android installation session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackagePartKind {
    BaseApk,
    SplitApk,
    ObbMain,
    ObbPatch,
}

/// Metadata for a single file staged over `virtio-fs` or streamed for installation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackagePart {
    pub kind: PackagePartKind,
    pub filename: String,
    /// Path accessible inside the guest (e.g. via the `virtio-fs` staging mount).
    pub guest_path: String,
    pub size_bytes: u64,
    pub sha256: String,
}

/// Summary of an application currently installed inside Android.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledAppInfo {
    pub package_name: String,
    pub label: String,
    pub version_name: String,
    pub version_code: i64,
    pub is_system_app: bool,
    /// Optional PNG bytes of the launcher icon so the host COSMIC library can cache it.
    pub icon_png: Option<Vec<u8>>,
}

/// Standard Android `KeyEvent` keycodes for navigation & volume controls.
pub mod keycodes {
    pub const KEYCODE_HOME: u32 = 3;
    pub const KEYCODE_BACK: u32 = 4;
    pub const KEYCODE_VOLUME_UP: u32 = 24;
    pub const KEYCODE_VOLUME_DOWN: u32 = 25;
    pub const KEYCODE_APP_SWITCH: u32 = 187;
}

/// Phase of a synthesized multi-touch finger contact injected into Android.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuestTouchAction {
    Down,
    Move,
    Up,
}

/// Pixel-space virtual multi-touch contact sent from the host keymapper to `cosmodroid-guest-agent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuestTouchPoint {
    pub slot: u8,
    pub tracking_id: i32,
    pub x_px: u32,
    pub y_px: u32,
    pub action: GuestTouchAction,
}

/// Active Android `VirtualDisplay` backing a standalone single-app COSMIC/Wayland window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VirtualDisplayInfo {
    pub display_id: u32,
    pub package_name: String,
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
}

/// Commands sent from the Linux host daemon to `cosmodroid-guest-agent`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "snake_case")]
pub enum GuestRequest {
    Handshake {
        host_version: String,
        protocol_version: u32,
    },
    Ping {
        timestamp_ms: u64,
    },
    ListInstalledApps {
        include_system: bool,
    },
    InstallPackage {
        session_id: String,
        package_name: String,
        parts: Vec<PackagePart>,
        grant_permissions: bool,
    },
    UninstallPackage {
        package_name: String,
    },
    LaunchApp {
        package_name: String,
        activity: Option<String>,
        /// When true, request a dedicated Android `VirtualDisplay` for single-app window mode.
        virtual_display: bool,
    },
    OpenVirtualDisplayApp {
        package_name: String,
        width: u32,
        height: u32,
        dpi: u32,
    },
    CloseVirtualDisplay {
        display_id: u32,
    },
    StopApp {
        package_name: String,
    },
    GetForegroundApp,
    SetClipboard {
        text: String,
    },
    InjectKeyEvent {
        keycode: u32,
    },
    InjectTouchEvents {
        events: Vec<GuestTouchPoint>,
    },
    SetDisplayMode {
        width: u32,
        height: u32,
        dpi: u32,
        refresh_rate_hz: u32,
    },
    SetFpsLimit {
        fps_limit: u32,
        mute_audio: bool,
    },
    SimulateLocation {
        latitude: f64,
        longitude: f64,
        altitude_m: f64,
    },
    SimulateBattery {
        level_percent: u8,
        charging: bool,
    },
    SetAirplaneMode {
        enabled: bool,
    },
    Shutdown,
}

/// Replies returned by `cosmodroid-guest-agent` in response to a `GuestRequest`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", content = "data", rename_all = "snake_case")]
pub enum GuestResponse {
    HandshakeAck {
        agent_version: String,
        protocol_version: u32,
        android_api_level: u32,
        android_abi: String,
    },
    Pong {
        echo_timestamp_ms: u64,
    },
    InstalledApps {
        apps: Vec<InstalledAppInfo>,
    },
    ForegroundApp {
        package_name: Option<String>,
    },
    VirtualDisplayOpened {
        info: VirtualDisplayInfo,
    },
    Ok,
    Error {
        code: String,
        message: String,
    },
}

/// Unsolicited asynchronous events pushed from Android to the Linux host daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
pub enum GuestEvent {
    AgentReady {
        boot_duration_ms: u64,
    },
    ForegroundAppChanged {
        package_name: String,
    },
    InstallProgress {
        session_id: String,
        percent: u8,
        stage: String,
    },
    NotificationPosted {
        package_name: String,
        title: String,
        body: String,
    },
    ClipboardChanged {
        text: String,
    },
}
