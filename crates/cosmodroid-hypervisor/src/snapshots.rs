//! Named per-instance `userdata` disk snapshot manager (create, list, restore, delete).
//!
//! Snapshots are stored under `<instance_dir>/snapshots/<name>/` with atomic `snapshot.ron`
//! metadata and a copied `userdata.qcow2` image so snapshots work cleanly across both `QEMU`
//! and `crosvm` backends without requiring live hypervisor support.

use std::path::{Path, PathBuf};

use chrono::Utc;
use cosmodroid_core::InstanceSnapshotInfo;

use crate::HypervisorError;

const SNAPSHOT_META_FILE: &str = "snapshot.ron";
const SNAPSHOT_DISK_FILE: &str = "userdata.qcow2";

/// Validates a user-supplied snapshot name (ASCII alphanumeric, `-`, `_`, `.`; no path traversal).
pub fn validate_snapshot_name(name: &str) -> Result<String, HypervisorError> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err(HypervisorError::DiskOperation(
            "snapshot name must be 1..=64 characters".into(),
        ));
    }
    if trimmed.starts_with('.')
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(HypervisorError::DiskOperation(format!(
            "invalid snapshot name '{trimmed}' (use letters, digits, '-', '_', '.')"
        )));
    }
    Ok(trimmed.to_string())
}

/// Captures a named snapshot of `userdata_disk` under `snapshots_dir/<name>/`.
pub async fn create_snapshot(
    snapshots_dir: &Path,
    userdata_disk: &Path,
    name: &str,
    description: impl Into<String>,
) -> Result<InstanceSnapshotInfo, HypervisorError> {
    let valid_name = validate_snapshot_name(name)?;
    if !userdata_disk.is_file() {
        return Err(HypervisorError::DiskOperation(format!(
            "cannot snapshot missing userdata disk at {}",
            userdata_disk.display()
        )));
    }

    let snap_dir = snapshots_dir.join(&valid_name);
    if snap_dir.exists() {
        return Err(HypervisorError::DiskOperation(format!(
            "snapshot '{valid_name}' already exists"
        )));
    }
    tokio::fs::create_dir_all(&snap_dir).await?;

    let target_disk = snap_dir.join(SNAPSHOT_DISK_FILE);
    let size_bytes = tokio::fs::copy(userdata_disk, &target_disk).await?;

    let info = InstanceSnapshotInfo {
        name: valid_name,
        created_at: Utc::now(),
        size_bytes,
        description: description.into(),
    };

    let meta_path = snap_dir.join(SNAPSHOT_META_FILE);
    let tmp_meta = snap_dir.join("snapshot.ron.tmp");
    let pretty = ron::ser::PrettyConfig::default();
    let encoded = ron::ser::to_string_pretty(&info, pretty).map_err(|e| {
        HypervisorError::DiskOperation(format!("failed to serialize snapshot metadata: {e}"))
    })?;
    tokio::fs::write(&tmp_meta, encoded).await?;
    tokio::fs::rename(&tmp_meta, &meta_path).await?;
    Ok(info)
}

/// Lists all snapshots stored under `snapshots_dir`, newest first.
pub async fn list_snapshots(
    snapshots_dir: &Path,
) -> Result<Vec<InstanceSnapshotInfo>, HypervisorError> {
    if !snapshots_dir.exists() {
        return Ok(Vec::new());
    }
    let mut entries = tokio::fs::read_dir(snapshots_dir).await?;
    let mut items = Vec::new();
    while let Some(entry) = entries.next_entry().await? {
        let meta_path = entry.path().join(SNAPSHOT_META_FILE);
        if !meta_path.is_file() {
            continue;
        }
        let raw = tokio::fs::read_to_string(&meta_path).await?;
        if let Ok(info) = ron::from_str::<InstanceSnapshotInfo>(&raw) {
            items.push(info);
        }
    }
    items.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(items)
}

/// Atomically restores a previously saved snapshot back onto `userdata_disk`.
pub async fn restore_snapshot(
    snapshots_dir: &Path,
    userdata_disk: &Path,
    name: &str,
) -> Result<InstanceSnapshotInfo, HypervisorError> {
    let valid_name = validate_snapshot_name(name)?;
    let snap_dir = snapshots_dir.join(&valid_name);
    let source_disk = snap_dir.join(SNAPSHOT_DISK_FILE);
    let meta_path = snap_dir.join(SNAPSHOT_META_FILE);
    if !source_disk.is_file() || !meta_path.is_file() {
        return Err(HypervisorError::DiskOperation(format!(
            "snapshot '{valid_name}' not found"
        )));
    }

    if let Some(parent) = userdata_disk.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let tmp_disk = sibling_tmp_path(userdata_disk);
    tokio::fs::copy(&source_disk, &tmp_disk).await?;
    tokio::fs::rename(&tmp_disk, userdata_disk).await?;

    let raw = tokio::fs::read_to_string(&meta_path).await?;
    ron::from_str::<InstanceSnapshotInfo>(&raw).map_err(|e| {
        HypervisorError::DiskOperation(format!("corrupt snapshot metadata for '{valid_name}': {e}"))
    })
}

/// Permanently deletes a named snapshot directory.
pub async fn delete_snapshot(snapshots_dir: &Path, name: &str) -> Result<(), HypervisorError> {
    let valid_name = validate_snapshot_name(name)?;
    let snap_dir = snapshots_dir.join(&valid_name);
    if !snap_dir.exists() {
        return Err(HypervisorError::DiskOperation(format!(
            "snapshot '{valid_name}' not found"
        )));
    }
    tokio::fs::remove_dir_all(&snap_dir).await?;
    Ok(())
}

fn sibling_tmp_path(target: &Path) -> PathBuf {
    let mut os = target.as_os_str().to_os_string();
    os.push(".restore.tmp");
    PathBuf::from(os)
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn rejects_invalid_or_traversal_snapshot_names() {
        assert!(validate_snapshot_name("before-patch_1.2").is_ok());
        assert!(validate_snapshot_name("").is_err());
        assert!(validate_snapshot_name("../escape").is_err());
        assert!(validate_snapshot_name(".hidden").is_err());
        assert!(validate_snapshot_name("has space").is_err());
    }

    #[tokio::test]
    async fn creates_lists_restores_and_deletes_snapshot_atomically() {
        let root = std::env::temp_dir().join(format!("cosmodroid-snap-{}", Uuid::new_v4()));
        let snaps = root.join("snapshots");
        let disk = root.join("userdata.qcow2");
        tokio::fs::create_dir_all(&root).await.unwrap();
        tokio::fs::write(&disk, b"CLEAN_STATE_V1").await.unwrap();

        let created = create_snapshot(&snaps, &disk, "clean-v1", "Before reroll")
            .await
            .unwrap();
        assert_eq!(created.name, "clean-v1");
        assert_eq!(created.size_bytes, 14);

        // Mutate live disk then restore clean snapshot
        tokio::fs::write(&disk, b"DIRTY_MUTATION").await.unwrap();
        let listed = list_snapshots(&snaps).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].description, "Before reroll");

        restore_snapshot(&snaps, &disk, "clean-v1").await.unwrap();
        assert_eq!(tokio::fs::read(&disk).await.unwrap(), b"CLEAN_STATE_V1");

        delete_snapshot(&snaps, "clean-v1").await.unwrap();
        assert_eq!(list_snapshots(&snaps).await.unwrap().len(), 0);

        let _ = tokio::fs::remove_dir_all(&root).await;
    }
}
