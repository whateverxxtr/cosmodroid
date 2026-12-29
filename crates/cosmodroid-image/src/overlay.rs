//! Modular read-only `EROFS` overlay manager (`microG`, optional user-installed ARM
//! translators, and optional Google Services overlays).
//!
//! Overlays are mounted alongside `system.erofs` and `vendor.erofs` as additional read-only
//! `virtio-blk` devices without mutating the base GPL-3.0 Android image.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use cosmodroid_core::{CosmoDroidPaths, OverlayModuleKind};
use futures_util::StreamExt;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;

use crate::{ImageError, compute_sha256_file};

/// Persistent metadata describing an installed read-only `EROFS` overlay module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverlayRecord {
    pub id: String,
    pub name: String,
    pub kind: OverlayModuleKind,
    pub version: String,
    pub description: String,
    pub filename: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub enabled: bool,
    /// Optional minimum Android API level required by this overlay (inclusive).
    #[serde(default)]
    pub min_api: Option<u32>,
    /// Optional maximum Android API level supported by this overlay (inclusive).
    #[serde(default)]
    pub max_api: Option<u32>,
    pub installed_at: DateTime<Utc>,
}

impl OverlayRecord {
    /// Returns `true` when this overlay is compatible with `android_api_level`.
    pub const fn is_compatible_with_api(&self, android_api_level: u32) -> bool {
        let meets_min = match self.min_api {
            Some(min) => android_api_level >= min,
            None => true,
        };
        let meets_max = match self.max_api {
            Some(max) => android_api_level <= max,
            None => true,
        };
        meets_min && meets_max
    }
}

/// On-disk registry stored at `<overlays_dir>/registry.json`.
#[derive(Debug, Default, Serialize, Deserialize)]
struct OverlayRegistry {
    schema_version: u32,
    #[serde(default)]
    overlays: Vec<OverlayRecord>,
}

/// Parameters required when installing a new overlay module into [`OverlayManager`].
#[derive(Debug, Clone)]
pub struct OverlayInstallSpec {
    pub id: String,
    pub name: String,
    pub kind: OverlayModuleKind,
    pub version: String,
    pub description: String,
    pub expected_sha256: Option<String>,
    pub enable_on_install: bool,
    pub min_api: Option<u32>,
    pub max_api: Option<u32>,
}

/// Manages modular read-only overlay images under [`CosmoDroidPaths::overlays_dir`].
#[derive(Debug, Clone)]
pub struct OverlayManager {
    paths: CosmoDroidPaths,
    http: Client,
}

impl OverlayManager {
    /// Creates an [`OverlayManager`] bound to `paths`.
    pub fn new(paths: CosmoDroidPaths) -> Result<Self, ImageError> {
        let http = Client::builder()
            .user_agent(format!("CosmoDroid/{}", cosmodroid_core::APP_VERSION))
            .build()
            .map_err(|err| ImageError::Http(err.to_string()))?;
        Ok(Self { paths, http })
    }

    /// Path to the JSON registry of installed overlay modules.
    pub fn registry_path(&self) -> PathBuf {
        self.paths.overlays_dir().join("registry.json")
    }

    /// Path to a specific overlay's image file on disk.
    pub fn overlay_file_path(&self, record: &OverlayRecord) -> PathBuf {
        self.paths
            .overlays_dir()
            .join(&record.id)
            .join(&record.filename)
    }

    /// Lists all installed overlay modules sorted deterministically by kind and ID.
    pub fn list(&self) -> Result<Vec<OverlayRecord>, ImageError> {
        let mut items = self.load_registry()?.overlays;
        items.sort_by(|a, b| overlay_sort_key(a).cmp(&overlay_sort_key(b)));
        Ok(items)
    }

    /// Returns all currently enabled overlays whose backing `.erofs` image exists on disk.
    pub fn enabled_overlay_mounts(&self) -> Result<Vec<(OverlayRecord, PathBuf)>, ImageError> {
        let mut mounts = Vec::new();
        for rec in self.list()? {
            if rec.enabled {
                let path = self.overlay_file_path(&rec);
                if path.is_file() {
                    mounts.push((rec, path));
                }
            }
        }
        Ok(mounts)
    }

    /// Returns enabled overlays compatible with `android_api_level` and not excluded in
    /// `disabled_ids` for a specific VM instance.
    pub fn compatible_overlays_for(
        &self,
        android_api_level: u32,
        disabled_ids: &[String],
    ) -> Result<Vec<(OverlayRecord, PathBuf)>, ImageError> {
        let mut mounts = Vec::new();
        for (rec, path) in self.enabled_overlay_mounts()? {
            if rec.is_compatible_with_api(android_api_level)
                && !disabled_ids.iter().any(|id| id == &rec.id)
            {
                mounts.push((rec, path));
            }
        }
        Ok(mounts)
    }

    /// Installs a read-only overlay image from a local `.erofs`, `.img`, or `.erofs.zst` file.
    pub async fn install_from_local_file(
        &self,
        spec: &OverlayInstallSpec,
        source_path: &Path,
    ) -> Result<OverlayRecord, ImageError> {
        validate_overlay_id(&spec.id)?;
        validate_api_range(spec.min_api, spec.max_api)?;
        if !source_path.is_file() {
            return Err(ImageError::MissingArtifact(source_path.to_path_buf()));
        }

        let target_dir = self.paths.overlays_dir().join(&spec.id);
        tokio::fs::create_dir_all(&target_dir)
            .await
            .map_err(|source| ImageError::Io {
                path: target_dir.clone(),
                source,
            })?;

        let filename = format!("{}.erofs", spec.id);
        let final_path = target_dir.join(&filename);
        let tmp_path = target_dir.join(format!("{filename}.tmp"));

        let is_zst = source_path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zst"));
        if is_zst {
            let src = source_path.to_path_buf();
            let dst = tmp_path.clone();
            tokio::task::spawn_blocking(move || decompress_zst_file(&src, &dst))
                .await
                .map_err(|err| ImageError::Decompress {
                    path: source_path.to_path_buf(),
                    reason: err.to_string(),
                })??;
        } else {
            tokio::fs::copy(source_path, &tmp_path)
                .await
                .map_err(|source| ImageError::Io {
                    path: tmp_path.clone(),
                    source,
                })?;
        }

        self.finalize_overlay_install(spec, filename, tmp_path, final_path)
            .await
    }

    /// Downloads, optionally decompresses (`.zst`), verifies, and registers an overlay from HTTP(S).
    pub async fn install_from_url(
        &self,
        spec: &OverlayInstallSpec,
        url: &str,
    ) -> Result<OverlayRecord, ImageError> {
        validate_overlay_id(&spec.id)?;
        validate_api_range(spec.min_api, spec.max_api)?;
        let target_dir = self.paths.overlays_dir().join(&spec.id);
        tokio::fs::create_dir_all(&target_dir)
            .await
            .map_err(|source| ImageError::Io {
                path: target_dir.clone(),
                source,
            })?;

        let raw_tmp = target_dir.join(format!("{}.download.part", spec.id));
        let resp = self
            .http
            .get(url)
            .send()
            .await
            .map_err(|err| ImageError::Http(format!("overlay download failed: {err}")))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(ImageError::Http(format!(
                "overlay URL returned HTTP {status}"
            )));
        }

        let mut file =
            tokio::fs::File::create(&raw_tmp)
                .await
                .map_err(|source| ImageError::Io {
                    path: raw_tmp.clone(),
                    source,
                })?;
        let mut stream = resp.bytes_stream();
        while let Some(chunk_res) = stream.next().await {
            let chunk = chunk_res
                .map_err(|err| ImageError::Http(format!("overlay stream error: {err}")))?;
            file.write_all(&chunk)
                .await
                .map_err(|source| ImageError::Io {
                    path: raw_tmp.clone(),
                    source,
                })?;
        }
        file.flush().await.map_err(|source| ImageError::Io {
            path: raw_tmp.clone(),
            source,
        })?;
        drop(file);

        let filename = format!("{}.erofs", spec.id);
        let final_path = target_dir.join(&filename);
        let tmp_path = target_dir.join(format!("{filename}.tmp"));

        let clean_url = url.split('?').next().unwrap_or(url);
        let is_zst = Path::new(clean_url)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zst"));
        if is_zst {
            let src = raw_tmp.clone();
            let dst = tmp_path.clone();
            tokio::task::spawn_blocking(move || decompress_zst_file(&src, &dst))
                .await
                .map_err(|err| ImageError::Decompress {
                    path: raw_tmp.clone(),
                    reason: err.to_string(),
                })??;
            let _ = tokio::fs::remove_file(&raw_tmp).await;
        } else {
            tokio::fs::rename(&raw_tmp, &tmp_path)
                .await
                .map_err(|source| ImageError::Io {
                    path: tmp_path.clone(),
                    source,
                })?;
        }

        self.finalize_overlay_install(spec, filename, tmp_path, final_path)
            .await
    }

    /// Toggles whether an installed overlay is mounted at VM boot.
    pub fn set_enabled(&self, id: &str, enabled: bool) -> Result<OverlayRecord, ImageError> {
        let mut reg = self.load_registry()?;
        let Some(entry) = reg.overlays.iter_mut().find(|o| o.id == id) else {
            return Err(ImageError::OverlayNotFound(id.to_string()));
        };
        entry.enabled = enabled;
        let updated = entry.clone();
        self.save_registry(&reg)?;
        Ok(updated)
    }

    /// Re-verifies the `SHA-256` checksum of an installed overlay image on disk.
    pub async fn verify(&self, id: &str) -> Result<(), ImageError> {
        let reg = self.load_registry()?;
        let Some(rec) = reg.overlays.iter().find(|o| o.id == id) else {
            return Err(ImageError::OverlayNotFound(id.to_string()));
        };
        self.verify_record(rec).await
    }

    /// Re-verifies the `SHA-256` checksum of every installed overlay image on disk,
    /// returning the sorted list of verified overlay IDs.
    pub async fn verify_all(&self) -> Result<Vec<String>, ImageError> {
        let items = self.list()?;
        let mut verified = Vec::with_capacity(items.len());
        for rec in &items {
            self.verify_record(rec).await?;
            verified.push(rec.id.clone());
        }
        Ok(verified)
    }

    async fn verify_record(&self, rec: &OverlayRecord) -> Result<(), ImageError> {
        let path = self.overlay_file_path(rec);
        if !path.is_file() {
            return Err(ImageError::MissingArtifact(path));
        }
        let actual = compute_sha256_file(&path).await?;
        if !actual.eq_ignore_ascii_case(&rec.sha256) {
            return Err(ImageError::ChecksumMismatch {
                filename: rec.filename.clone(),
                expected: rec.sha256.clone(),
                actual,
            });
        }
        Ok(())
    }

    /// Removes an installed overlay module from disk and from `registry.json`.
    pub fn remove(&self, id: &str) -> Result<bool, ImageError> {
        let mut reg = self.load_registry()?;
        let before = reg.overlays.len();
        reg.overlays.retain(|o| o.id != id);
        if reg.overlays.len() == before {
            return Ok(false);
        }
        self.save_registry(&reg)?;
        let dir = self.paths.overlays_dir().join(id);
        if dir.exists() {
            fs::remove_dir_all(&dir).map_err(|source| ImageError::Io { path: dir, source })?;
        }
        Ok(true)
    }

    async fn finalize_overlay_install(
        &self,
        spec: &OverlayInstallSpec,
        filename: String,
        tmp_path: PathBuf,
        final_path: PathBuf,
    ) -> Result<OverlayRecord, ImageError> {
        let actual_sha = compute_sha256_file(&tmp_path).await?;
        if let Some(expected) = &spec.expected_sha256
            && !actual_sha.eq_ignore_ascii_case(expected)
        {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return Err(ImageError::ChecksumMismatch {
                filename,
                expected: expected.to_ascii_lowercase(),
                actual: actual_sha,
            });
        }

        let size_bytes = tokio::fs::metadata(&tmp_path)
            .await
            .map_err(|source| ImageError::Io {
                path: tmp_path.clone(),
                source,
            })?
            .len();

        tokio::fs::rename(&tmp_path, &final_path)
            .await
            .map_err(|source| ImageError::Io {
                path: final_path.clone(),
                source,
            })?;

        let record = OverlayRecord {
            id: spec.id.clone(),
            name: spec.name.clone(),
            kind: spec.kind,
            version: spec.version.clone(),
            description: spec.description.clone(),
            filename,
            sha256: actual_sha,
            size_bytes,
            enabled: spec.enable_on_install,
            min_api: spec.min_api,
            max_api: spec.max_api,
            installed_at: Utc::now(),
        };

        let mut reg = self.load_registry()?;
        reg.overlays.retain(|o| o.id != record.id);
        reg.overlays.push(record.clone());
        self.save_registry(&reg)?;
        Ok(record)
    }

    fn load_registry(&self) -> Result<OverlayRegistry, ImageError> {
        let path = self.registry_path();
        if !path.is_file() {
            return Ok(OverlayRegistry {
                schema_version: 1,
                overlays: Vec::new(),
            });
        }
        let raw = fs::read_to_string(&path).map_err(|source| ImageError::Io {
            path: path.clone(),
            source,
        })?;
        serde_json::from_str(&raw).map_err(|err| ImageError::ManifestParse {
            path,
            reason: err.to_string(),
        })
    }

    fn save_registry(&self, reg: &OverlayRegistry) -> Result<(), ImageError> {
        let path = self.registry_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|source| ImageError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let encoded = serde_json::to_vec_pretty(reg).map_err(|err| ImageError::ManifestParse {
            path: path.clone(),
            reason: err.to_string(),
        })?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, encoded).map_err(|source| ImageError::Io {
            path: tmp.clone(),
            source,
        })?;
        fs::rename(&tmp, &path).map_err(|source| ImageError::Io { path, source })?;
        Ok(())
    }
}

/// Parses an [`OverlayModuleKind`] from CLI / IPC string codes (`microg`, `arm_translator`, `google_services`).
pub fn parse_overlay_kind(raw: &str) -> Result<OverlayModuleKind, ImageError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "microg" | "micro_g" => Ok(OverlayModuleKind::MicroG),
        "arm" | "arm_translator" | "translator" => Ok(OverlayModuleKind::ArmTranslator),
        "gapps" | "google_services" | "gms" => Ok(OverlayModuleKind::GoogleServices),
        other => Err(ImageError::InvalidOverlay(format!(
            "unknown overlay kind '{other}' (expected microg, arm_translator, or google_services)"
        ))),
    }
}

/// Formats an [`OverlayModuleKind`] as a stable `snake_case` IPC code.
pub const fn overlay_kind_code(kind: OverlayModuleKind) -> &'static str {
    match kind {
        OverlayModuleKind::MicroG => "micro_g",
        OverlayModuleKind::ArmTranslator => "arm_translator",
        OverlayModuleKind::GoogleServices => "google_services",
    }
}

fn validate_overlay_id(id: &str) -> Result<(), ImageError> {
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
        || id.contains("..")
    {
        return Err(ImageError::InvalidOverlay(format!(
            "invalid overlay id '{id}' (use alphanumeric, '-', '_', '.')"
        )));
    }
    Ok(())
}

fn validate_api_range(min_api: Option<u32>, max_api: Option<u32>) -> Result<(), ImageError> {
    if let (Some(min), Some(max)) = (min_api, max_api)
        && min > max
    {
        return Err(ImageError::InvalidOverlay(format!(
            "min_api ({min}) cannot exceed max_api ({max})"
        )));
    }
    Ok(())
}

fn overlay_sort_key(rec: &OverlayRecord) -> (u8, &str) {
    let rank = match rec.kind {
        OverlayModuleKind::MicroG => 0,
        OverlayModuleKind::ArmTranslator => 1,
        OverlayModuleKind::GoogleServices => 2,
    };
    (rank, rec.id.as_str())
}

fn decompress_zst_file(src: &Path, dst: &Path) -> Result<(), ImageError> {
    let input = fs::File::open(src).map_err(|source| ImageError::Io {
        path: src.to_path_buf(),
        source,
    })?;
    let mut decoder =
        zstd::stream::read::Decoder::new(input).map_err(|err| ImageError::Decompress {
            path: src.to_path_buf(),
            reason: err.to_string(),
        })?;
    let mut output = fs::File::create(dst).map_err(|source| ImageError::Io {
        path: dst.to_path_buf(),
        source,
    })?;
    io::copy(&mut decoder, &mut output).map_err(|err| ImageError::Decompress {
        path: src.to_path_buf(),
        reason: err.to_string(),
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[tokio::test]
    async fn installs_verifies_toggles_and_removes_zstd_erofs_overlay() {
        let root = std::env::temp_dir().join(format!("cd-ovl-{}", Uuid::new_v4()));
        let paths = CosmoDroidPaths::under_root(&root);
        paths.ensure_all().unwrap();

        let raw_payload = b"synthetic-microg-erofs-image-bytes";
        let compressed = zstd::stream::encode_all(&raw_payload[..], 3).unwrap();
        let src_zst = root.join("microg.erofs.zst");
        tokio::fs::write(&src_zst, &compressed).await.unwrap();

        let mgr = OverlayManager::new(paths).unwrap();
        let spec = OverlayInstallSpec {
            id: "microg-core".into(),
            name: "microG GmsCore (Open Source)".into(),
            kind: OverlayModuleKind::MicroG,
            version: "0.3.6".into(),
            description: "Open-source GMS implementation".into(),
            expected_sha256: None,
            enable_on_install: true,
            min_api: Some(34),
            max_api: Some(36),
        };

        let installed = mgr.install_from_local_file(&spec, &src_zst).await.unwrap();
        assert_eq!(installed.size_bytes, raw_payload.len() as u64);
        assert!(installed.enabled);
        assert_eq!(installed.min_api, Some(34));
        assert_eq!(installed.max_api, Some(36));

        mgr.verify("microg-core").await.unwrap();
        assert_eq!(mgr.verify_all().await.unwrap(), vec!["microg-core"]);
        assert_eq!(mgr.enabled_overlay_mounts().unwrap().len(), 1);

        let disabled = mgr.set_enabled("microg-core", false).unwrap();
        assert!(!disabled.enabled);
        assert_eq!(mgr.enabled_overlay_mounts().unwrap().len(), 0);

        assert!(mgr.remove("microg-core").unwrap());
        assert_eq!(mgr.list().unwrap().len(), 0);

        let _ = tokio::fs::remove_dir_all(&root).await;
    }

    #[tokio::test]
    async fn filters_overlays_by_api_level_and_instance_exclusions() {
        let root = std::env::temp_dir().join(format!("cd-ovl-api-{}", Uuid::new_v4()));
        let paths = CosmoDroidPaths::under_root(&root);
        paths.ensure_all().unwrap();

        let raw = root.join("layer.erofs");
        tokio::fs::write(&raw, b"erofs-overlay-bytes")
            .await
            .unwrap();
        let mgr = OverlayManager::new(paths).unwrap();

        mgr.install_from_local_file(
            &OverlayInstallSpec {
                id: "microg-api35".into(),
                name: "microG A15+".into(),
                kind: OverlayModuleKind::MicroG,
                version: "0.3.6".into(),
                description: "Android 15+ microG".into(),
                expected_sha256: None,
                enable_on_install: true,
                min_api: Some(35),
                max_api: Some(36),
            },
            &raw,
        )
        .await
        .unwrap();

        mgr.install_from_local_file(
            &OverlayInstallSpec {
                id: "arm-legacy".into(),
                name: "Legacy Translator".into(),
                kind: OverlayModuleKind::ArmTranslator,
                version: "1.0".into(),
                description: "Android 14 only".into(),
                expected_sha256: None,
                enable_on_install: true,
                min_api: Some(34),
                max_api: Some(34),
            },
            &raw,
        )
        .await
        .unwrap();

        // Android 15 (API 35) only mounts microg-api35
        let api35 = mgr.compatible_overlays_for(35, &[]).unwrap();
        assert_eq!(api35.len(), 1);
        assert_eq!(api35[0].0.id, "microg-api35");

        // Per-instance disable list excludes microg-api35
        let excluded = mgr
            .compatible_overlays_for(35, &["microg-api35".to_string()])
            .unwrap();
        assert_eq!(excluded.len(), 0);

        // Inverted range is rejected
        let bad = mgr
            .install_from_local_file(
                &OverlayInstallSpec {
                    id: "bad-range".into(),
                    name: "Bad".into(),
                    kind: OverlayModuleKind::MicroG,
                    version: "1.0".into(),
                    description: "bad".into(),
                    expected_sha256: None,
                    enable_on_install: true,
                    min_api: Some(36),
                    max_api: Some(34),
                },
                &raw,
            )
            .await
            .unwrap_err();
        assert!(matches!(bad, ImageError::InvalidOverlay(_)));

        let _ = tokio::fs::remove_dir_all(&root).await;
    }
}
