//! Core domain models, configuration types, device profiles, and XDG directory
//! resolution shared across all `CosmoDroid` crates.

pub mod error;
pub mod image;
pub mod instance;
pub mod multi_instance;
pub mod paths;
pub mod shortcuts;
pub mod storage;

pub use error::{CoreError, Result};
pub use image::{
    AndroidAbi, ArtifactRole, ImageArtifact, ImageChannel, ImageManifest, OverlayModuleKind,
};
pub use instance::{
    DeviceProfile, DisplayConfig, GpuBackend, HypervisorKind, InstanceConfig, InstanceState,
    Orientation, ResourceConfig,
};
pub use multi_instance::{
    EcoModeConfig, EcoModePolicy, GeoLocation, InstanceLayoutPreset, InstanceSnapshotInfo,
    ResourceBudgetReport, SensorSimulationConfig, SyncSessionConfig, evaluate_resource_budget,
    scale_touch_coordinate,
};
pub use paths::CosmoDroidPaths;
pub use shortcuts::{
    AppShortcutSpec, remove_app_shortcut, render_desktop_entry, shortcut_filename,
    user_applications_dir, write_app_shortcut,
};
pub use storage::{ConfigRepository, FIRST_GUEST_VSOCK_CID, GlobalConfig};

/// Application identifier following reverse-DNS convention for Flatpak / COSMIC / XDG portals.
pub const APP_ID: &str = "io.github.cosmodroid.CosmoDroid";

/// Human-readable application name.
pub const APP_NAME: &str = "CosmoDroid";

/// Effective semantic version stamped at build time.
///
/// Defaults to `CARGO_PKG_VERSION`, and can be overridden via `COSMODROID_BUILD_VERSION`
/// during GitHub Actions auto-releases so every published binary matches its GitHub Release tag.
pub const APP_VERSION: &str = env!("COSMODROID_EFFECTIVE_VERSION");

#[cfg(test)]
mod tests {
    use super::APP_VERSION;

    #[test]
    fn app_version_is_non_empty_semver_without_v_prefix() {
        assert_ne!(APP_VERSION, "");
        assert!(!APP_VERSION.starts_with(['v', 'V']));
        assert!(APP_VERSION.split('.').count() >= 3);
    }
}
