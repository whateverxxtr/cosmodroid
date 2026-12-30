//! Virtual machine instance configuration, GPU backend options, and device spoofing profiles.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{CoreError, Result};
use crate::image::AndroidAbi;
use crate::multi_instance::{EcoModeConfig, SensorSimulationConfig};

const fn default_fps_limit() -> u32 {
    60
}

/// Hypervisor backend used to execute Android virtual machines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HypervisorKind {
    /// QEMU 9.2+ with KVM (`virtio-gpu-gl` Venus/VirGL or `virtio-gpu-rutabaga`).
    Qemu,
    /// Google's Rust-based `crosvm` with KVM and `gfxstream` / Venus.
    Crosvm,
}

impl HypervisorKind {
    /// Canonical lowercase identifier.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Qemu => "qemu",
            Self::Crosvm => "crosvm",
        }
    }

    /// Parses a hypervisor backend string (`"qemu"` or `"crosvm"`).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "qemu" => Some(Self::Qemu),
            "crosvm" => Some(Self::Crosvm),
            _ => None,
        }
    }
}

/// Host 3D graphics acceleration backend exposed to the Android guest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuBackend {
    /// Automatically choose the best supported backend based on `cosmodroid-doctor`.
    Auto,
    /// VirtIO-GPU Venus (Vulkan paravirtualization via `virglrenderer` + Mesa).
    Venus,
    /// Google `gfxstream` (GLES/Vulkan forwarding via `rutabaga_gfx` — ideal for crosvm & NVIDIA).
    Gfxstream,
    /// VirtIO-GPU `VirGL` (OpenGL ES paravirtualization via `virglrenderer`).
    Virgl,
    /// CPU-based `SwiftShader` / Lavapipe fallback when 3D hardware acceleration is unavailable.
    SwiftShader,
}

impl GpuBackend {
    /// Returns a concise human-readable label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (Recommended)",
            Self::Venus => "VirtIO-GPU Venus (Vulkan)",
            Self::Gfxstream => "gfxstream (Vulkan + GLES)",
            Self::Virgl => "VirtIO-GPU VirGL (OpenGL ES)",
            Self::SwiftShader => "Software Fallback (SwiftShader/Lavapipe)",
        }
    }

    /// Canonical `snake_case` identifier.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Venus => "venus",
            Self::Gfxstream => "gfxstream",
            Self::Virgl => "virgl",
            Self::SwiftShader => "swiftshader",
        }
    }

    /// Parses a GPU backend identifier.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "venus" => Some(Self::Venus),
            "gfxstream" => Some(Self::Gfxstream),
            "virgl" => Some(Self::Virgl),
            "swiftshader" | "software" | "llvmpipe" => Some(Self::SwiftShader),
            _ => None,
        }
    }
}

/// Screen orientation for an Android VM instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Orientation {
    Landscape,
    Portrait,
}

/// Virtual display parameters for an Android instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayConfig {
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
    pub refresh_rate_hz: u32,
    pub orientation: Orientation,
}

impl Default for DisplayConfig {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            dpi: 320,
            refresh_rate_hz: 60,
            orientation: Orientation::Landscape,
        }
    }
}

/// CPU, RAM, VRAM, and disk quota allocations for a VM instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceConfig {
    pub vcpus: u32,
    pub memory_mib: u32,
    pub gpu_hostmem_mib: u32,
    pub userdata_quota_gib: u32,
}

impl Default for ResourceConfig {
    fn default() -> Self {
        Self {
            vcpus: 4,
            memory_mib: 4096,
            gpu_hostmem_mib: 2048,
            userdata_quota_gib: 32,
        }
    }
}

/// Virtual Android device identity used both inside the VM and for Play Store API queries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceProfile {
    pub id: String,
    pub display_name: String,
    pub manufacturer: String,
    pub model: String,
    pub brand: String,
    pub device_codename: String,
    pub sdk_version: u32,
    pub supported_abis: Vec<AndroidAbi>,
    pub default_display: DisplayConfig,
}

impl DeviceProfile {
    /// Built-in high-compatibility device profiles shipped with `CosmoDroid`.
    pub fn built_in_presets() -> Vec<Self> {
        vec![
            Self::rog_phone_9(),
            Self::pixel_9_pro(),
            Self::galaxy_tab_s10(),
        ]
    }

    /// Gaming-focused high-refresh-rate landscape phone profile.
    pub fn rog_phone_9() -> Self {
        Self {
            id: "asus-rog-phone-9".into(),
            display_name: "ASUS ROG Phone 9 (Gaming)".into(),
            manufacturer: "asus".into(),
            model: "ASUS_AI2501".into(),
            brand: "asus".into(),
            device_codename: "AI2501".into(),
            sdk_version: 35,
            supported_abis: vec![AndroidAbi::X86_64, AndroidAbi::Arm64V8a],
            default_display: DisplayConfig {
                width: 1920,
                height: 1080,
                dpi: 320,
                refresh_rate_hz: 120,
                orientation: Orientation::Landscape,
            },
        }
    }

    /// Balanced Google Pixel flagship profile.
    pub fn pixel_9_pro() -> Self {
        Self {
            id: "google-pixel-9-pro".into(),
            display_name: "Google Pixel 9 Pro".into(),
            manufacturer: "Google".into(),
            model: "Pixel 9 Pro".into(),
            brand: "google".into(),
            device_codename: "caiman".into(),
            sdk_version: 35,
            supported_abis: vec![AndroidAbi::X86_64, AndroidAbi::Arm64V8a],
            default_display: DisplayConfig {
                width: 1280,
                height: 2856,
                dpi: 480,
                refresh_rate_hz: 120,
                orientation: Orientation::Portrait,
            },
        }
    }

    /// Large-screen tablet profile ideal for desktop productivity & strategy games.
    pub fn galaxy_tab_s10() -> Self {
        Self {
            id: "samsung-galaxy-tab-s10".into(),
            display_name: "Samsung Galaxy Tab S10 (Tablet)".into(),
            manufacturer: "samsung".into(),
            model: "SM-X820".into(),
            brand: "samsung".into(),
            device_codename: "gts10p".into(),
            sdk_version: 35,
            supported_abis: vec![AndroidAbi::X86_64, AndroidAbi::Arm64V8a],
            default_display: DisplayConfig {
                width: 2560,
                height: 1600,
                dpi: 320,
                refresh_rate_hz: 120,
                orientation: Orientation::Landscape,
            },
        }
    }
}

/// Lifecycle state of an Android VM instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstanceState {
    Stopped,
    Starting,
    Running,
    Paused,
    Stopping,
    Failed,
}

/// Complete persistent configuration of a single `CosmoDroid` VM instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceConfig {
    pub id: Uuid,
    pub name: String,
    /// ID of the shared read-only `ImageManifest` this instance boots from.
    pub image_id: String,
    pub hypervisor: HypervisorKind,
    pub gpu_backend: GpuBackend,
    pub resources: ResourceConfig,
    pub display: DisplayConfig,
    pub device_profile: DeviceProfile,
    /// Unique `virtio-vsock` Context ID (`>= 3`) assigned to this VM.
    pub vsock_cid: u32,
    pub enable_audio: bool,
    /// Forward host PipeWire/PulseAudio microphone input into the Android VM (voice chat/calls).
    #[serde(default = "default_enable_microphone")]
    pub enable_microphone: bool,
    /// Optional Linux V4L2/USB webcam selector (`"vid:pid"` or `"/dev/videoN"`) passed to Android.
    #[serde(default)]
    pub webcam_device: Option<String>,
    pub enable_shared_folder: bool,
    /// Overlay IDs explicitly disabled for this VM instance even when globally enabled.
    #[serde(default)]
    pub disabled_overlays: Vec<String>,
    /// Optional user-defined group/tag for batch multi-instance operations (e.g. `"Main"`, `"Farm"`).
    #[serde(default)]
    pub group: Option<String>,
    /// Maximum target framerate (`5..=240`) applied when foregrounded.
    #[serde(default = "default_fps_limit")]
    pub fps_limit: u32,
    /// Eco-Mode throttling/pause policy for background resource savings.
    #[serde(default)]
    pub eco_mode: EcoModeConfig,
    /// Virtual GPS, battery, and airplane-mode simulation state.
    #[serde(default)]
    pub sensors: SensorSimulationConfig,
    pub created_at: DateTime<Utc>,
}

const fn default_enable_microphone() -> bool {
    true
}

impl InstanceConfig {
    /// Creates a sensible default gaming instance bound to a given base image ID.
    pub fn new_default(
        name: impl Into<String>,
        image_id: impl Into<String>,
        vsock_cid: u32,
    ) -> Self {
        let profile = DeviceProfile::rog_phone_9();
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            image_id: image_id.into(),
            hypervisor: HypervisorKind::Qemu,
            gpu_backend: GpuBackend::Auto,
            resources: ResourceConfig::default(),
            display: profile.default_display,
            device_profile: profile,
            vsock_cid,
            enable_audio: true,
            enable_microphone: true,
            webcam_device: None,
            enable_shared_folder: true,
            disabled_overlays: Vec::new(),
            group: None,
            fps_limit: default_fps_limit(),
            eco_mode: EcoModeConfig::default(),
            sensors: SensorSimulationConfig::default(),
            created_at: Utc::now(),
        }
    }

    /// Returns the effective target FPS taking active Eco-Mode throttling into account.
    pub const fn effective_fps_cap(&self) -> u32 {
        if self.eco_mode.enabled {
            self.eco_mode.normalized().target_fps
        } else {
            self.fps_limit
        }
    }

    /// Validates configuration invariants before passing to a hypervisor backend.
    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(CoreError::InvalidConfig(
                "instance name cannot be empty".into(),
            ));
        }
        if self.resources.vcpus == 0 {
            return Err(CoreError::InvalidConfig("vcpus must be at least 1".into()));
        }
        if self.resources.memory_mib < 1024 {
            return Err(CoreError::InvalidConfig(
                "memory_mib must be at least 1024 MiB for Android".into(),
            ));
        }
        if self.vsock_cid < 3 {
            return Err(CoreError::InvalidConfig(
                "vsock_cid must be >= 3 (0-2 are reserved by virtio-vsock)".into(),
            ));
        }
        if self.display.width < 320 || self.display.height < 320 {
            return Err(CoreError::InvalidConfig(
                "display dimensions must be at least 320x320".into(),
            ));
        }
        if !(5..=240).contains(&self.fps_limit) {
            return Err(CoreError::InvalidConfig(
                "fps_limit must be between 5 and 240".into(),
            ));
        }
        if self.sensors.battery_percent > 100 {
            return Err(CoreError::InvalidConfig(
                "battery_percent must be between 0 and 100".into(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_instance_validates_cleanly() {
        let cfg = InstanceConfig::new_default("Main Gaming", "aosp-15-x86_64", 10);
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn reserved_vsock_cid_is_rejected() {
        let cfg = InstanceConfig::new_default("Bad CID", "aosp-15-x86_64", 2);
        assert!(cfg.validate().is_err());
    }
}
