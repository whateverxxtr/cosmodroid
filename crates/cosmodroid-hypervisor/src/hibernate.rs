//! VM Instant Resume (`resume.vmstate`) fingerprinting and metadata management.
//!
//! Stores a hardware/configuration fingerprint alongside QEMU's saved RAM state so that any
//! change to vCPUs, RAM, GPU backend, display geometry, audio/mic, webcam, or base image
//! automatically invalidates stale state files instead of causing a QEMU migration error.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use cosmodroid_core::{GpuBackend, InstanceConfig};
use serde::{Deserialize, Serialize};

use crate::HypervisorError;

/// Binary RAM/device state file written by QMP `migrate file:...` and loaded via `-incoming file:...`.
pub const HIBERNATE_STATE_FILE: &str = "resume.vmstate";

/// Atomic RON metadata recording the exact VM hardware fingerprint matching [`HIBERNATE_STATE_FILE`].
pub const HIBERNATE_META_FILE: &str = "resume.meta.ron";

/// Metadata stored next to a hibernated VM RAM snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HibernateMetadata {
    pub fingerprint: String,
    pub saved_at: DateTime<Utc>,
    pub size_bytes: u64,
}

/// Computes a deterministic hardware & boot-mode fingerprint for validating Instant Resume states.
#[must_use]
pub fn compute_vm_fingerprint(
    config: &InstanceConfig,
    iso_mode: bool,
    resolved_gpu: GpuBackend,
) -> String {
    let cam = config.webcam_device.as_deref().unwrap_or("none");
    format!(
        "v1|img={}|hv={}|gpu={}|iso={}|cpu={}|ram={}|res={}x{}|aud={}|mic={}|cam={}",
        config.image_id,
        config.hypervisor.as_str(),
        resolved_gpu.as_str(),
        iso_mode,
        config.resources.vcpus,
        config.resources.memory_mib,
        config.display.width,
        config.display.height,
        config.enable_audio,
        config.enable_microphone,
        cam,
    )
}

/// Returns `true` when both the binary state file and its metadata exist under `instance_dir`.
#[must_use]
pub fn has_hibernate_state(instance_dir: &Path) -> bool {
    instance_dir.join(HIBERNATE_STATE_FILE).is_file()
        && instance_dir.join(HIBERNATE_META_FILE).is_file()
}

/// Returns the path to `resume.vmstate` only if it exists and its stored fingerprint matches
/// `expected_fingerprint` verbatim.
#[must_use]
pub fn valid_hibernate_state_path(
    instance_dir: &Path,
    expected_fingerprint: &str,
) -> Option<PathBuf> {
    let state_path = instance_dir.join(HIBERNATE_STATE_FILE);
    let meta_path = instance_dir.join(HIBERNATE_META_FILE);
    if !state_path.is_file() || !meta_path.is_file() {
        return None;
    }
    let raw = std::fs::read_to_string(&meta_path).ok()?;
    let meta: HibernateMetadata = ron::from_str(&raw).ok()?;
    if meta.fingerprint == expected_fingerprint && meta.size_bytes > 0 {
        Some(state_path)
    } else {
        None
    }
}

/// Atomically writes `resume.meta.ron` after QEMU finishes saving `resume.vmstate`.
pub async fn write_hibernate_metadata(
    instance_dir: &Path,
    fingerprint: String,
    state_path: &Path,
) -> Result<HibernateMetadata, HypervisorError> {
    let size_bytes = tokio::fs::metadata(state_path).await?.len();
    let meta = HibernateMetadata {
        fingerprint,
        saved_at: Utc::now(),
        size_bytes,
    };
    let encoded =
        ron::ser::to_string_pretty(&meta, ron::ser::PrettyConfig::default()).map_err(|e| {
            HypervisorError::DiskOperation(format!("failed to serialize hibernate metadata: {e}"))
        })?;
    let tmp_path = instance_dir.join("resume.meta.ron.tmp");
    let final_path = instance_dir.join(HIBERNATE_META_FILE);
    tokio::fs::write(&tmp_path, encoded).await?;
    tokio::fs::rename(&tmp_path, &final_path).await?;
    Ok(meta)
}

/// Removes any saved Instant Resume RAM state and metadata for `instance_dir`.
pub async fn clear_hibernate_state(instance_dir: &Path) {
    let _ = tokio::fs::remove_file(instance_dir.join(HIBERNATE_STATE_FILE)).await;
    let _ = tokio::fs::remove_file(instance_dir.join(HIBERNATE_META_FILE)).await;
    let _ = tokio::fs::remove_file(instance_dir.join("resume.meta.ron.tmp")).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[tokio::test]
    async fn validates_matching_fingerprint_and_rejects_hardware_drift() {
        let dir = std::env::temp_dir().join(format!("cosmodroid-hib-{}", Uuid::new_v4()));
        tokio::fs::create_dir_all(&dir).await.unwrap();

        let mut cfg = InstanceConfig::new_default("Engine", "bliss-16", 10);
        let fp = compute_vm_fingerprint(&cfg, true, GpuBackend::Virgl);
        let state_path = dir.join(HIBERNATE_STATE_FILE);
        tokio::fs::write(&state_path, b"FAKE_VMSTATE_DATA")
            .await
            .unwrap();
        let meta = write_hibernate_metadata(&dir, fp.clone(), &state_path)
            .await
            .unwrap();
        assert_eq!(meta.size_bytes, 17);
        assert!(has_hibernate_state(&dir));
        assert_eq!(valid_hibernate_state_path(&dir, &fp), Some(state_path));

        // Changing host RAM or webcam must invalidate the old RAM snapshot
        cfg.resources.memory_mib = 8192;
        let drifted_fp = compute_vm_fingerprint(&cfg, true, GpuBackend::Virgl);
        assert_eq!(valid_hibernate_state_path(&dir, &drifted_fp), None);

        clear_hibernate_state(&dir).await;
        assert!(!has_hibernate_state(&dir));
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }
}
