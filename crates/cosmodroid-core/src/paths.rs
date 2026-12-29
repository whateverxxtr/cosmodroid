//! Standard Linux XDG directory layout for `CosmoDroid`.

use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{CoreError, Result};

/// Resolved filesystem paths used by `CosmoDroid` across config, data, cache, and runtime dirs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CosmoDroidPaths {
    /// Configuration root (`~/.config/cosmodroid`), holding profiles and keymaps.
    pub config_dir: PathBuf,
    /// Persistent data root (`~/.local/share/cosmodroid`), holding images and VM instances.
    pub data_dir: PathBuf,
    /// Cache root (`~/.cache/cosmodroid`), holding downloads and store media cache.
    pub cache_dir: PathBuf,
    /// Ephemeral runtime root (`$XDG_RUNTIME_DIR/cosmodroid`), holding IPC and QMP sockets.
    pub runtime_dir: PathBuf,
}

impl CosmoDroidPaths {
    /// Resolves paths using XDG Base Directory specifications.
    pub fn resolve() -> Result<Self> {
        let project = ProjectDirs::from("io.github", "cosmodroid", "cosmodroid")
            .ok_or(CoreError::XdgResolutionFailed)?;

        let runtime_dir = project.runtime_dir().map_or_else(
            || std::env::temp_dir().join("cosmodroid-runtime"),
            Path::to_path_buf,
        );

        Ok(Self {
            config_dir: project.config_dir().to_path_buf(),
            data_dir: project.data_dir().to_path_buf(),
            cache_dir: project.cache_dir().to_path_buf(),
            runtime_dir,
        })
    }

    /// Creates a path layout rooted under a custom directory (useful for tests or portable mode).
    pub fn under_root(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref();
        Self {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            cache_dir: root.join("cache"),
            runtime_dir: root.join("runtime"),
        }
    }

    /// Directory where downloaded, read-only Android `EROFS` system images are stored.
    pub fn images_dir(&self) -> PathBuf {
        self.data_dir.join("images")
    }

    /// Directory for a specific downloaded image version.
    pub fn image_dir(&self, image_id: &str) -> PathBuf {
        self.images_dir().join(image_id)
    }

    /// Directory where optional modular overlays (`microG`, translators, etc.) are stored.
    pub fn overlays_dir(&self) -> PathBuf {
        self.data_dir.join("overlays")
    }

    /// Directory where per-instance Copy-on-Write `userdata` disks and metadata live.
    pub fn instances_dir(&self) -> PathBuf {
        self.data_dir.join("instances")
    }

    /// Directory for a specific VM instance.
    pub fn instance_dir(&self, instance_id: Uuid) -> PathBuf {
        self.instances_dir().join(instance_id.to_string())
    }

    /// Directory storing named `userdata` disk snapshots for an instance.
    pub fn instance_snapshots_dir(&self, instance_id: Uuid) -> PathBuf {
        self.instance_dir(instance_id).join("snapshots")
    }

    /// Control socket path used by `crosvm` (`suspend`/`resume`/`stop`) for an instance.
    pub fn crosvm_control_socket(&self, instance_id: Uuid) -> PathBuf {
        self.runtime_dir.join(format!("crosvm-{instance_id}.sock"))
    }

    /// Directory where per-package RON/JSON keymapper profiles are stored.
    pub fn keymaps_dir(&self) -> PathBuf {
        self.config_dir.join("keymaps")
    }

    /// Directory for temporary APK / image downloads before verification.
    pub fn downloads_dir(&self) -> PathBuf {
        self.cache_dir.join("downloads")
    }

    /// Directory for cached Play Store / F-Droid app icons and screenshots.
    pub fn store_cache_dir(&self) -> PathBuf {
        self.cache_dir.join("store")
    }

    /// Unix socket path for the local `CosmoDroid` daemon.
    pub fn daemon_socket(&self) -> PathBuf {
        self.runtime_dir.join("daemon.sock")
    }

    /// Creates all top-level directories if they do not yet exist.
    pub fn ensure_all(&self) -> Result<()> {
        let dirs = [
            self.config_dir.as_path(),
            self.data_dir.as_path(),
            self.cache_dir.as_path(),
            self.runtime_dir.as_path(),
        ];

        for dir in dirs {
            std::fs::create_dir_all(dir).map_err(|source| CoreError::Io {
                path: dir.to_path_buf(),
                source,
            })?;
        }

        for sub in [
            self.images_dir(),
            self.overlays_dir(),
            self.instances_dir(),
            self.keymaps_dir(),
            self.downloads_dir(),
            self.store_cache_dir(),
        ] {
            std::fs::create_dir_all(&sub).map_err(|source| CoreError::Io { path: sub, source })?;
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_root_layout_creates_expected_subpaths() {
        let paths = CosmoDroidPaths::under_root("/tmp/cosmodroid-test-root");
        let id = Uuid::nil();

        assert_eq!(
            paths.images_dir(),
            PathBuf::from("/tmp/cosmodroid-test-root/data/images")
        );
        assert_eq!(
            paths.instance_dir(id),
            PathBuf::from(format!("/tmp/cosmodroid-test-root/data/instances/{id}"))
        );
        assert_eq!(
            paths.keymaps_dir(),
            PathBuf::from("/tmp/cosmodroid-test-root/config/keymaps")
        );
        assert_eq!(
            paths.daemon_socket(),
            PathBuf::from("/tmp/cosmodroid-test-root/runtime/daemon.sock")
        );
    }
}
