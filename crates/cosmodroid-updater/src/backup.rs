//! Portable profile backup and restore (`.zip`) for `config.ron`, `.ron` keymapper profiles,
//! VM instance metadata, and optional `userdata` disk snapshots (never bundling credentials).

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use cosmodroid_core::CosmoDroidPaths;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

use crate::UpdaterError;
use crate::github_updater::validate_relative_archive_path;

/// Inventory stored inside `backup-manifest.json` at the root of a backup archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupManifest {
    pub schema_version: u32,
    pub cosmodroid_version: String,
    pub created_at: DateTime<Utc>,
    pub includes_snapshots: bool,
    pub entries: Vec<BackupFileEntry>,
}

/// Single archived file entry and its `SHA-256` digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupFileEntry {
    pub archive_path: String,
    pub sha256: String,
    pub size_bytes: u64,
}

/// Summary returned after exporting or restoring a `CosmoDroid` backup archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupSummary {
    pub archive_path: PathBuf,
    pub file_count: usize,
    pub total_bytes: u64,
    pub includes_snapshots: bool,
}

/// Exports `config.ron`, all `keymaps/*.ron`, all `instances/*/instance.ron`, and optionally
/// `instances/*/snapshots/**` into a portable `.zip` archive (excluding `play_session.json`).
pub fn export_backup(
    paths: &CosmoDroidPaths,
    output_zip: &Path,
    include_snapshots: bool,
) -> Result<BackupSummary, UpdaterError> {
    if let Some(parent) = output_zip.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let file = File::create(output_zip)?;
    let mut zip = ZipWriter::new(file);
    let opts = SimpleFileOptions::default();
    let mut entries = Vec::new();

    // 1. config.ron
    let cfg_path = paths.config_dir.join("config.ron");
    if cfg_path.is_file() {
        add_file_entry(&mut zip, &cfg_path, "config/config.ron", opts, &mut entries)?;
    }

    // 2. keymaps/*.ron
    let keymaps_dir = paths.keymaps_dir();
    if keymaps_dir.is_dir() {
        for entry in fs::read_dir(&keymaps_dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_file()
                && path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("ron"))
                && let Some(name) = path.file_name().and_then(|n| n.to_str())
            {
                add_file_entry(
                    &mut zip,
                    &path,
                    &format!("config/keymaps/{name}"),
                    opts,
                    &mut entries,
                )?;
            }
        }
    }

    // 3. instances/<uuid>/instance.ron (+ optional snapshots)
    let instances_dir = paths.instances_dir();
    if instances_dir.is_dir() {
        for inst_entry in fs::read_dir(&instances_dir)? {
            let inst_entry = inst_entry?;
            let inst_dir = inst_entry.path();
            let Some(inst_name) = inst_dir.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let ron_file = inst_dir.join("instance.ron");
            if ron_file.is_file() {
                add_file_entry(
                    &mut zip,
                    &ron_file,
                    &format!("data/instances/{inst_name}/instance.ron"),
                    opts,
                    &mut entries,
                )?;
            }
            if include_snapshots {
                let snaps = inst_dir.join("snapshots");
                if snaps.is_dir() {
                    archive_dir_recursive(
                        &mut zip,
                        &snaps,
                        &format!("data/instances/{inst_name}/snapshots"),
                        opts,
                        &mut entries,
                    )?;
                }
            }
        }
    }

    let manifest = BackupManifest {
        schema_version: 1,
        cosmodroid_version: cosmodroid_core::APP_VERSION.into(),
        created_at: Utc::now(),
        includes_snapshots: include_snapshots,
        entries: entries.clone(),
    };
    zip.start_file("backup-manifest.json", opts)?;
    zip.write_all(serde_json::to_string_pretty(&manifest)?.as_bytes())?;

    let mut finished = zip.finish()?;
    finished.flush()?;
    let total_bytes = fs::metadata(output_zip)?.len();

    Ok(BackupSummary {
        archive_path: output_zip.to_path_buf(),
        file_count: entries.len(),
        total_bytes,
        includes_snapshots: include_snapshots,
    })
}

/// Restores a previously exported `CosmoDroid` backup archive into `paths` with strict
/// zip-slip protection and `SHA-256` manifest verification.
pub fn import_backup(
    paths: &CosmoDroidPaths,
    archive_path: &Path,
) -> Result<BackupSummary, UpdaterError> {
    paths.ensure_all()?;
    let file = File::open(archive_path)?;
    let mut zip = ZipArchive::new(file)?;

    let mut manifest: Option<BackupManifest> = None;
    if let Ok(mut mf) = zip.by_name("backup-manifest.json") {
        let mut raw = String::new();
        std::io::Read::read_to_string(&mut mf, &mut raw)?;
        manifest = Some(serde_json::from_str(&raw)?);
    }

    let mut restored_files = 0usize;
    let mut restored_bytes = 0u64;
    let mut saw_snapshots = false;

    for idx in 0..zip.len() {
        let mut entry = zip.by_index(idx)?;
        let entry_name = entry.name()?.into_owned();
        if entry_name == "backup-manifest.json" || entry.is_dir() {
            continue;
        }
        let rel = validate_relative_archive_path(&entry_name)?;
        let rel_str = rel.to_string_lossy();

        let dest = if let Some(sub) = rel_str.strip_prefix("config/") {
            if sub.contains("play_session") {
                continue;
            }
            paths.config_dir.join(sub)
        } else if let Some(sub) = rel_str.strip_prefix("data/") {
            if sub.contains("/snapshots/") {
                saw_snapshots = true;
            }
            paths.data_dir.join(sub)
        } else {
            return Err(UpdaterError::UnsafeArchivePath(entry_name));
        };

        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut entry, &mut bytes)?;
        let actual_sha = hex::encode(Sha256::digest(&bytes));
        if let Some(ref mf) = manifest
            && let Some(expected) = mf.entries.iter().find(|e| e.archive_path == entry_name)
            && expected.sha256 != actual_sha
        {
            return Err(UpdaterError::ChecksumMismatch {
                asset: entry_name,
                expected: expected.sha256.clone(),
                actual: actual_sha,
            });
        }

        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = dest.with_extension("restore.tmp");
        fs::write(&tmp, &bytes)?;
        fs::rename(&tmp, &dest)?;
        restored_files += 1;
        restored_bytes = restored_bytes.saturating_add(bytes.len() as u64);
    }

    Ok(BackupSummary {
        archive_path: archive_path.to_path_buf(),
        file_count: restored_files,
        total_bytes: restored_bytes,
        includes_snapshots: saw_snapshots,
    })
}

fn add_file_entry(
    zip: &mut ZipWriter<File>,
    src: &Path,
    archive_path: &str,
    opts: SimpleFileOptions,
    entries: &mut Vec<BackupFileEntry>,
) -> Result<(), UpdaterError> {
    let bytes = fs::read(src)?;
    let sha256 = hex::encode(Sha256::digest(&bytes));
    zip.start_file(archive_path, opts)?;
    zip.write_all(&bytes)?;
    entries.push(BackupFileEntry {
        archive_path: archive_path.to_string(),
        sha256,
        size_bytes: bytes.len() as u64,
    });
    Ok(())
}

fn archive_dir_recursive(
    zip: &mut ZipWriter<File>,
    dir: &Path,
    prefix: &str,
    opts: SimpleFileOptions,
    entries: &mut Vec<BackupFileEntry>,
) -> Result<(), UpdaterError> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let child_prefix = format!("{prefix}/{name}");
        if path.is_dir() {
            archive_dir_recursive(zip, &path, &child_prefix, opts, entries)?;
        } else if path.is_file() {
            add_file_entry(zip, &path, &child_prefix, opts, entries)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmodroid_core::{ConfigRepository, InstanceConfig};
    use cosmodroid_input::{KeymapProfile, KeymapRepository};
    use uuid::Uuid;

    #[test]
    fn exports_and_restores_config_keymaps_and_instances_with_sha256() {
        let src_root = std::env::temp_dir().join(format!("cd-bak-src-{}", Uuid::new_v4()));
        let dst_root = std::env::temp_dir().join(format!("cd-bak-dst-{}", Uuid::new_v4()));
        let src_paths = CosmoDroidPaths::under_root(&src_root);
        let dst_paths = CosmoDroidPaths::under_root(&dst_root);
        src_paths.ensure_all().unwrap();

        let repo = ConfigRepository::new(src_paths.clone());
        let mut g = repo.load_global_config().unwrap();
        g.github_repo = "myuser/cosmodroid".into();
        repo.save_global_config(&g).unwrap();

        let inst = InstanceConfig::new_default("Migrated VM", "aosp-15", 6);
        repo.save_instance(&inst).unwrap();

        let km_repo = KeymapRepository::new(src_paths.clone());
        km_repo
            .save_profile(&KeymapProfile::fps_template("com.example.fps"))
            .unwrap();

        let archive = src_root.join("cosmodroid-backup.zip");
        let exp = export_backup(&src_paths, &archive, false).unwrap();
        assert_eq!(exp.file_count, 3);

        let imp = import_backup(&dst_paths, &archive).unwrap();
        assert_eq!(imp.file_count, 3);

        let restored_repo = ConfigRepository::new(dst_paths.clone());
        assert_eq!(
            restored_repo.load_global_config().unwrap().github_repo,
            "myuser/cosmodroid"
        );
        assert_eq!(
            restored_repo.list_instances().unwrap()[0].name,
            "Migrated VM"
        );
        assert!(
            KeymapRepository::new(dst_paths)
                .load_profile("com.example.fps")
                .is_ok()
        );

        let _ = fs::remove_dir_all(&src_root);
        let _ = fs::remove_dir_all(&dst_root);
    }
}
