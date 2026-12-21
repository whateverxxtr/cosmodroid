//! Copy-on-Write (`qcow2`) `userdata` disk management via `qemu-img`.
//!
//! All instances share the same read-only `system.erofs` and `vendor.erofs` base images;
//! only per-instance `userdata.qcow2` disks are created or cloned as sparse overlays.

use std::path::Path;

use serde::Deserialize;
use tokio::process::Command;

use crate::HypervisorError;

/// Subset of `qemu-img info --output=json` metadata for disk reporting.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Qcow2DiskInfo {
    pub format: String,
    #[serde(rename = "virtual-size")]
    pub virtual_size_bytes: u64,
    #[serde(rename = "actual-size")]
    pub actual_size_bytes: u64,
    #[serde(rename = "backing-filename")]
    pub backing_filename: Option<String>,
}

/// Builds `qemu-img` arguments for creating a new sparse `qcow2` `userdata` disk.
pub fn build_create_qcow2_args(disk_path: &Path, quota_gib: u32) -> Vec<String> {
    vec![
        "create".into(),
        "-f".into(),
        "qcow2".into(),
        "-o".into(),
        "preallocation=off,lazy_refcounts=on".into(),
        disk_path.display().to_string(),
        format!("{}G", quota_gib.max(4)),
    ]
}

/// Builds `qemu-img` arguments for instant `CoW` cloning of an existing `userdata.qcow2`
/// (used by Multi-Instance cloning without duplicating gigabytes of game data).
pub fn build_clone_qcow2_args(backing_disk: &Path, clone_disk: &Path) -> Vec<String> {
    vec![
        "create".into(),
        "-f".into(),
        "qcow2".into(),
        "-b".into(),
        backing_disk.display().to_string(),
        "-F".into(),
        "qcow2".into(),
        clone_disk.display().to_string(),
    ]
}

/// Parses `qemu-img info --output=json` stdout into [`Qcow2DiskInfo`].
pub fn parse_qemu_img_info_json(json_str: &str) -> Result<Qcow2DiskInfo, HypervisorError> {
    serde_json::from_str(json_str)
        .map_err(|e| HypervisorError::DiskOperation(format!("invalid qemu-img JSON output: {e}")))
}

/// Ensures an instance's `userdata.qcow2` exists, creating a sparse `qcow2` disk if missing.
pub async fn ensure_userdata_disk(disk_path: &Path, quota_gib: u32) -> Result<(), HypervisorError> {
    if disk_path.exists() {
        return Ok(());
    }
    if let Some(parent) = disk_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let args = build_create_qcow2_args(disk_path, quota_gib);
    run_qemu_img(&args).await
}

/// Creates a lightweight `CoW` overlay `qcow2` backed by an existing `userdata.qcow2`.
pub async fn clone_userdata_cow(
    backing_disk: &Path,
    clone_disk: &Path,
) -> Result<(), HypervisorError> {
    if !backing_disk.exists() {
        return Err(HypervisorError::DiskOperation(format!(
            "backing disk does not exist: {}",
            backing_disk.display()
        )));
    }
    if let Some(parent) = clone_disk.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let args = build_clone_qcow2_args(backing_disk, clone_disk);
    run_qemu_img(&args).await
}

/// Queries virtual and actual allocated bytes of a `qcow2` disk using `qemu-img info`.
pub async fn inspect_disk(disk_path: &Path) -> Result<Qcow2DiskInfo, HypervisorError> {
    let output = Command::new("qemu-img")
        .args(["info", "--output=json"])
        .arg(disk_path)
        .output()
        .await
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                HypervisorError::BinaryNotFound {
                    binary: "qemu-img".into(),
                }
            } else {
                HypervisorError::Io(err)
            }
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(HypervisorError::DiskOperation(format!(
            "qemu-img info failed: {}",
            stderr.trim()
        )));
    }

    parse_qemu_img_info_json(&String::from_utf8_lossy(&output.stdout))
}

async fn run_qemu_img(args: &[String]) -> Result<(), HypervisorError> {
    let output = Command::new("qemu-img")
        .args(args)
        .output()
        .await
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                HypervisorError::BinaryNotFound {
                    binary: "qemu-img".into(),
                }
            } else {
                HypervisorError::Io(err)
            }
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(HypervisorError::DiskOperation(format!(
            "qemu-img failed ({}): {}",
            output.status,
            stderr.trim()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn builds_sparse_qcow2_create_and_clone_arguments() {
        let disk = PathBuf::from("/data/instances/1/userdata.qcow2");
        let create = build_create_qcow2_args(&disk, 32);
        assert_eq!(create[0], "create");
        assert!(create.contains(&"32G".to_string()));
        assert!(create.contains(&"preallocation=off,lazy_refcounts=on".to_string()));

        let clone_path = PathBuf::from("/data/instances/2/userdata.qcow2");
        let clone = build_clone_qcow2_args(&disk, &clone_path);
        assert!(clone.contains(&"-b".to_string()));
        assert!(clone.contains(&disk.display().to_string()));
    }

    #[test]
    fn parses_qemu_img_json_info() {
        let sample = r#"{
            "virtual-size": 34359738368,
            "filename": "/tmp/userdata.qcow2",
            "format": "qcow2",
            "actual-size": 200704,
            "backing-filename": "/tmp/base.qcow2"
        }"#;
        let info = parse_qemu_img_info_json(sample).unwrap();
        assert_eq!(info.format, "qcow2");
        assert_eq!(info.virtual_size_bytes, 34_359_738_368);
        assert_eq!(info.actual_size_bytes, 200_704);
        assert_eq!(info.backing_filename.as_deref(), Some("/tmp/base.qcow2"));
    }
}
