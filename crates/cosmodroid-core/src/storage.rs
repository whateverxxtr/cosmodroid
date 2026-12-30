//! Persistent COSMIC-native `.ron` storage for global settings and multi-instance configs.
//!
//! All writes are performed atomically (write to a sibling `.tmp` file then rename) so a
//! power loss or crash never leaves a half-written `config.ron` or `instance.ron`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{CoreError, Result};
use crate::image::ImageChannel;
use crate::instance::{GpuBackend, HypervisorKind, InstanceConfig};
use crate::paths::CosmoDroidPaths;

/// First non-reserved `virtio-vsock` Context ID (`0..=2` are reserved by the kernel/hypervisor).
pub const FIRST_GUEST_VSOCK_CID: u32 = 3;

fn default_store_locale() -> String {
    "tr_TR".into()
}

fn default_store_country() -> String {
    "TR".into()
}

const fn default_stagger_boot_delay_secs() -> u64 {
    4
}

const fn default_ram_budget_warn_percent() -> u8 {
    80
}

fn default_github_repo() -> String {
    "whateverxxtr/cosmodroid".into()
}

const fn default_true() -> bool {
    true
}

const fn default_target_fps() -> u32 {
    60
}

const fn default_keymap_hud_opacity() -> u8 {
    72
}

const fn default_replay_buffer_secs() -> u16 {
    30
}

/// Global user preferences persisted at `~/.config/cosmodroid/config.ron`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct GlobalConfig {
    pub schema_version: u32,
    pub default_hypervisor: HypervisorKind,
    pub default_gpu_backend: GpuBackend,
    pub image_channel: ImageChannel,
    pub auto_download_image_on_first_launch: bool,
    pub create_desktop_shortcuts_on_install: bool,
    pub enable_eco_mode_when_unfocused: bool,
    #[serde(default = "default_store_locale")]
    pub store_locale: String,
    #[serde(default = "default_store_country")]
    pub store_country: String,
    #[serde(default)]
    pub play_dispenser_url: Option<String>,
    /// Delay in seconds between booting consecutive VMs during batch group starts.
    #[serde(default = "default_stagger_boot_delay_secs")]
    pub stagger_boot_delay_secs: u64,
    /// Host RAM utilization percentage (`50..=95`) at which the OOM Guard warns & suggests Eco-Mode.
    #[serde(default = "default_ram_budget_warn_percent")]
    pub ram_budget_warn_percent: u8,
    /// GitHub `owner/repo` slug polled for new `CosmoDroid` releases & self-updates.
    #[serde(default = "default_github_repo")]
    pub github_repo: String,
    /// Whether the app checks GitHub Releases for newer versions on startup.
    #[serde(default = "default_true")]
    pub check_app_updates_on_startup: bool,
    /// Whether the user has completed or dismissed the Phase 8 Onboarding Wizard.
    #[serde(default)]
    pub onboarding_completed: bool,
    /// Silently warm up the default Android background engine when `CosmoDroid` opens.
    #[serde(default = "default_true")]
    pub auto_start_engine_on_launch: bool,
    /// When `true`, skip the native COSMIC boot splash and show raw GRUB / Android boot frames.
    #[serde(default)]
    pub show_raw_boot_screen: bool,
    /// When `true`, automatically return to `CosmoDroid`'s `Uygulamalarım` view if the user exits
    /// an Android app back to the Android home launcher instead of showing the Bliss OS desktop.
    #[serde(default = "default_true")]
    pub hide_android_desktop: bool,
    /// Enable QEMU RAM state snapshot (`Instant Resume`) for ~2-second restarts when supported.
    #[serde(default = "default_true")]
    pub enable_instant_resume: bool,
    /// Keep the Android engine in low-power Eco-Sleep (paused, 0% CPU) when the window is closed/hidden.
    #[serde(default = "default_true")]
    pub background_eco_sleep_on_close: bool,
    /// Forward Android app notifications natively into COSMIC Desktop (`org.freedesktop.Notifications`).
    #[serde(default = "default_true")]
    pub forward_android_notifications: bool,
    /// Register a `StatusNotifierItem` icon in COSMIC's top panel Status Area for quick wake/sleep.
    #[serde(default = "default_true")]
    pub enable_system_tray: bool,
    /// Target presentation frame rate (`60`, `90`, or `120` FPS) for the embedded GPU viewport.
    #[serde(default = "default_target_fps")]
    pub target_fps: u32,
    /// Prefer QEMU `org.qemu.Display1` D-Bus GL / `DMA-BUF` display transport when QEMU supports it.
    #[serde(default)]
    pub prefer_dbus_gpu_display: bool,
    /// Use the persistent `wgpu` GPU texture & AMD `FidelityFX` CAS WGSL shader pipeline for rendering.
    #[serde(default = "default_true")]
    pub use_wgpu_gpu_viewport: bool,
    /// AMD `FidelityFX` Contrast Adaptive Sharpening intensity (`0` = off, `1..=100` = sharpened).
    #[serde(default)]
    pub cas_sharpness: u8,
    /// Opacity percentage (`15..=100`) of the transparent in-game `F2` Keymapper HUD overlay.
    #[serde(default = "default_keymap_hud_opacity")]
    pub keymap_hud_opacity: u8,
    /// Draw a crisp dynamic center crosshair when FPS mode or pointer lock is active.
    #[serde(default = "default_true")]
    pub show_fps_crosshair: bool,
    /// Maintain a rolling RAM replay ring buffer for instant `F10` clip saving.
    #[serde(default = "default_true")]
    pub enable_replay_buffer: bool,
    /// Rolling clip replay buffer duration in seconds (`10..=60`, default `30`).
    #[serde(default = "default_replay_buffer_secs")]
    pub replay_buffer_secs: u16,
    /// Automatically activate curated built-in keymap profiles when launching supported games.
    #[serde(default = "default_true")]
    pub auto_apply_game_profile: bool,
    /// Accumulated active playtime in seconds per Android package name.
    #[serde(default)]
    pub app_playtime_secs: BTreeMap<String, u64>,
    /// Most recently launched Android package names (most recent first, max 12).
    #[serde(default)]
    pub recent_apps: Vec<String>,
}

impl Default for GlobalConfig {
    fn default() -> Self {
        Self {
            schema_version: 1,
            default_hypervisor: HypervisorKind::Qemu,
            default_gpu_backend: GpuBackend::Auto,
            image_channel: ImageChannel::Stable,
            auto_download_image_on_first_launch: true,
            create_desktop_shortcuts_on_install: true,
            enable_eco_mode_when_unfocused: true,
            store_locale: default_store_locale(),
            store_country: default_store_country(),
            play_dispenser_url: None,
            stagger_boot_delay_secs: default_stagger_boot_delay_secs(),
            ram_budget_warn_percent: default_ram_budget_warn_percent(),
            github_repo: default_github_repo(),
            check_app_updates_on_startup: true,
            onboarding_completed: false,
            auto_start_engine_on_launch: true,
            show_raw_boot_screen: false,
            hide_android_desktop: true,
            enable_instant_resume: true,
            background_eco_sleep_on_close: true,
            forward_android_notifications: true,
            enable_system_tray: true,
            target_fps: default_target_fps(),
            prefer_dbus_gpu_display: false,
            use_wgpu_gpu_viewport: true,
            cas_sharpness: 0,
            keymap_hud_opacity: default_keymap_hud_opacity(),
            show_fps_crosshair: true,
            enable_replay_buffer: true,
            replay_buffer_secs: default_replay_buffer_secs(),
            auto_apply_game_profile: true,
            app_playtime_secs: BTreeMap::new(),
            recent_apps: Vec::new(),
        }
    }
}

impl GlobalConfig {
    /// Moves `package_name` to the front of [`Self::recent_apps`] (capped at 12 entries).
    pub fn record_app_launch(&mut self, package_name: &str) {
        let trimmed = package_name.trim();
        if trimmed.is_empty() {
            return;
        }
        self.recent_apps.retain(|p| p != trimmed);
        self.recent_apps.insert(0, trimmed.to_string());
        self.recent_apps.truncate(12);
    }

    /// Accumulates `secs` of active usage for `package_name`.
    pub fn add_app_playtime(&mut self, package_name: &str, secs: u64) {
        let trimmed = package_name.trim();
        if trimmed.is_empty() || secs == 0 {
            return;
        }
        let entry = self
            .app_playtime_secs
            .entry(trimmed.to_string())
            .or_insert(0);
        *entry = entry.saturating_add(secs);
    }
}

/// Manages global `config.ron` and per-instance `instance.ron` files under [`CosmoDroidPaths`].
#[derive(Debug, Clone)]
pub struct ConfigRepository {
    paths: CosmoDroidPaths,
}

impl ConfigRepository {
    /// Creates a repository bound to the provided XDG path layout.
    pub const fn new(paths: CosmoDroidPaths) -> Self {
        Self { paths }
    }

    /// Returns the underlying path layout.
    pub const fn paths(&self) -> &CosmoDroidPaths {
        &self.paths
    }

    /// Path to the global `config.ron` file.
    pub fn global_config_path(&self) -> PathBuf {
        self.paths.config_dir.join("config.ron")
    }

    /// Path to a specific instance's `instance.ron` metadata file.
    pub fn instance_config_path(&self, id: Uuid) -> PathBuf {
        self.paths.instance_dir(id).join("instance.ron")
    }

    /// Loads `config.ron`, returning [`GlobalConfig::default`] if it has not been created yet.
    ///
    /// Legacy placeholder `github_repo` slugs (`cosmodroid/cosmodroid` or empty strings) are
    /// transparently migrated to the official repository so existing installations receive updates.
    pub fn load_global_config(&self) -> Result<GlobalConfig> {
        let path = self.global_config_path();
        if !path.exists() {
            return Ok(GlobalConfig::default());
        }
        let mut cfg: GlobalConfig = read_ron(&path)?;
        let repo = cfg.github_repo.trim();
        if repo.is_empty() || repo.eq_ignore_ascii_case("cosmodroid/cosmodroid") {
            cfg.github_repo = default_github_repo();
        }
        Ok(cfg)
    }

    /// Atomically persists `config.ron`.
    pub fn save_global_config(&self, config: &GlobalConfig) -> Result<()> {
        let path = self.global_config_path();
        write_ron_atomic(&path, config)
    }

    /// Lists all saved VM instances sorted deterministically by creation timestamp, then name.
    pub fn list_instances(&self) -> Result<Vec<InstanceConfig>> {
        let root = self.paths.instances_dir();
        if !root.exists() {
            return Ok(Vec::new());
        }

        let mut instances = Vec::new();
        let entries = fs::read_dir(&root).map_err(|source| CoreError::Io {
            path: root.clone(),
            source,
        })?;

        for entry in entries {
            let entry = entry.map_err(|source| CoreError::Io {
                path: root.clone(),
                source,
            })?;
            let config_file = entry.path().join("instance.ron");
            if config_file.is_file() {
                instances.push(read_ron::<InstanceConfig>(&config_file)?);
            }
        }

        instances.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(instances)
    }

    /// Loads a single instance by UUID.
    pub fn get_instance(&self, id: Uuid) -> Result<InstanceConfig> {
        let path = self.instance_config_path(id);
        if !path.exists() {
            return Err(CoreError::NotFound(format!("instance {id}")));
        }
        read_ron(&path)
    }

    /// Allocates the lowest unused `virtio-vsock` Context ID (`>= 3`) across all stored instances.
    pub fn allocate_next_vsock_cid(&self) -> Result<u32> {
        let used: BTreeSet<u32> = self
            .list_instances()?
            .into_iter()
            .map(|inst| inst.vsock_cid)
            .collect();

        let mut candidate = FIRST_GUEST_VSOCK_CID;
        while used.contains(&candidate) {
            candidate = candidate
                .checked_add(1)
                .ok_or_else(|| CoreError::InvalidConfig("exhausted vsock CID range".into()))?;
        }
        Ok(candidate)
    }

    /// Validates and atomically saves an [`InstanceConfig`] to disk, rejecting duplicate CIDs.
    pub fn save_instance(&self, instance: &InstanceConfig) -> Result<()> {
        instance.validate()?;

        for existing in self.list_instances()? {
            if existing.id != instance.id && existing.vsock_cid == instance.vsock_cid {
                return Err(CoreError::InvalidConfig(format!(
                    "vsock_cid {} is already assigned to instance '{}' ({})",
                    instance.vsock_cid, existing.name, existing.id
                )));
            }
        }

        let path = self.instance_config_path(instance.id);
        write_ron_atomic(&path, instance)
    }

    /// Deletes an instance directory (metadata and its local `CoW` disk) permanently.
    pub fn delete_instance(&self, id: Uuid) -> Result<()> {
        let dir = self.paths.instance_dir(id);
        if !dir.exists() {
            return Err(CoreError::NotFound(format!("instance {id}")));
        }
        fs::remove_dir_all(&dir).map_err(|source| CoreError::Io { path: dir, source })
    }
}

fn read_ron<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T> {
    let raw = fs::read_to_string(path).map_err(|source| CoreError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    ron::from_str(&raw).map_err(|source| CoreError::RonParse {
        path: path.to_path_buf(),
        source,
    })
}

fn write_ron_atomic<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| CoreError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }

    let pretty = ron::ser::PrettyConfig::new()
        .struct_names(true)
        .separate_tuple_members(true);
    let encoded = ron::ser::to_string_pretty(value, pretty)?;

    let tmp_path = path.with_extension("ron.tmp");
    fs::write(&tmp_path, format!("{encoded}\n")).map_err(|source| CoreError::Io {
        path: tmp_path.clone(),
        source,
    })?;
    fs::rename(&tmp_path, path).map_err(|source| CoreError::Io {
        path: path.to_path_buf(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_repo(tag: &str) -> (PathBuf, ConfigRepository) {
        let root = std::env::temp_dir().join(format!("cosmodroid-repo-{tag}-{}", Uuid::new_v4()));
        let paths = CosmoDroidPaths::under_root(&root);
        (root, ConfigRepository::new(paths))
    }

    #[test]
    fn global_config_round_trips_atomically() {
        let (root, repo) = temp_repo("global");
        assert_eq!(repo.load_global_config().unwrap(), GlobalConfig::default());

        let custom = GlobalConfig {
            default_gpu_backend: GpuBackend::Venus,
            image_channel: ImageChannel::Beta,
            ..GlobalConfig::default()
        };
        repo.save_global_config(&custom).unwrap();

        assert_eq!(repo.load_global_config().unwrap(), custom);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn instance_repository_allocates_unique_cids_and_prevents_collisions() {
        let (root, repo) = temp_repo("instances");

        let cid1 = repo.allocate_next_vsock_cid().unwrap();
        assert_eq!(cid1, FIRST_GUEST_VSOCK_CID);
        let inst1 = InstanceConfig::new_default("Gaming 1", "aosp-15", cid1);
        repo.save_instance(&inst1).unwrap();

        let cid2 = repo.allocate_next_vsock_cid().unwrap();
        assert_eq!(cid2, FIRST_GUEST_VSOCK_CID + 1);
        let inst2 = InstanceConfig::new_default("Gaming 2", "aosp-15", cid2);
        repo.save_instance(&inst2).unwrap();

        // Duplicate CID on a different instance must be rejected
        let dup = InstanceConfig::new_default("Duplicate", "aosp-15", cid1);
        assert!(repo.save_instance(&dup).is_err());

        let list = repo.list_instances().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(repo.get_instance(inst1.id).unwrap(), inst1);

        repo.delete_instance(inst1.id).unwrap();
        assert_eq!(repo.list_instances().unwrap().len(), 1);
        assert_eq!(
            repo.allocate_next_vsock_cid().unwrap(),
            FIRST_GUEST_VSOCK_CID
        );

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn load_global_config_migrates_legacy_github_repo_slug() {
        let (root, repo) = temp_repo("legacy-repo");
        let legacy = GlobalConfig {
            github_repo: "cosmodroid/cosmodroid".into(),
            ..GlobalConfig::default()
        };
        repo.save_global_config(&legacy).unwrap();
        assert_eq!(
            repo.load_global_config().unwrap().github_repo,
            "whateverxxtr/cosmodroid"
        );

        let custom = GlobalConfig {
            github_repo: "custom-org/cosmodroid-fork".into(),
            ..GlobalConfig::default()
        };
        repo.save_global_config(&custom).unwrap();
        assert_eq!(
            repo.load_global_config().unwrap().github_repo,
            "custom-org/cosmodroid-fork"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn global_config_tracks_recent_apps_and_playtime() {
        let mut cfg = GlobalConfig::default();
        assert!(cfg.auto_start_engine_on_launch);
        assert!(!cfg.show_raw_boot_screen);

        cfg.record_app_launch("com.aurora.store");
        cfg.record_app_launch("org.videolan.vlc");
        cfg.record_app_launch("com.aurora.store");
        assert_eq!(
            cfg.recent_apps,
            vec![
                "com.aurora.store".to_string(),
                "org.videolan.vlc".to_string()
            ]
        );

        cfg.add_app_playtime("com.aurora.store", 120);
        cfg.add_app_playtime("com.aurora.store", 60);
        assert_eq!(cfg.app_playtime_secs.get("com.aurora.store"), Some(&180));
    }
}
