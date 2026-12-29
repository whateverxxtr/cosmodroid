//! Streaming HTTP image catalog & downloader with `Range` resume, `zstd` decompression,
//! and strict SHA-256 verification before atomic installation.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use cosmodroid_core::{ArtifactRole, CosmoDroidPaths, ImageArtifact, ImageChannel, ImageManifest};
use futures_util::StreamExt;
use reqwest::header::{CONTENT_TYPE, RANGE};
use reqwest::{Client, StatusCode};
use semver::Version;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;
use tracing::{info, warn};

use crate::{DownloadProgress, ImageError, ImageManager, compute_sha256_file};

/// Default remote catalog URL for official `CosmoDroid` Android image releases.
pub const DEFAULT_CATALOG_URL: &str =
    "https://raw.githubusercontent.com/whateverxxtr/cosmodroid/main/images/catalog.json";

/// Default Android system image identifier in [`DEFAULT_CATALOG_URL`].
pub const DEFAULT_IMAGE_ID: &str = "bliss-os-16-x86_64";

/// Optional environment variable overriding [`DEFAULT_CATALOG_URL`] for local mirrors or testing.
pub const CATALOG_URL_ENV: &str = "COSMODROID_IMAGE_CATALOG";

/// Compiled-in fallback catalog used automatically if [`DEFAULT_CATALOG_URL`] cannot be reached.
const EMBEDDED_FALLBACK_CATALOG_JSON: &str = include_str!("../../../images/catalog.json");

const MAX_DOWNLOAD_ATTEMPTS: usize = 6;
const HTTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(25);
const HTTP_READ_TIMEOUT: Duration = Duration::from_secs(45);

/// Wire structure of a remote image catalog JSON document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageCatalog {
    pub schema_version: u32,
    pub images: Vec<ImageManifest>,
}

/// Summary of an available incremental update for a locally installed Android image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageUpdateInfo {
    pub image_id: String,
    pub installed_version: Version,
    pub available_version: Version,
    pub channel: ImageChannel,
    /// Filenames of artifacts whose `SHA-256` changed and need to be downloaded.
    pub changed_artifacts: Vec<String>,
    /// Compressed bytes required to download ONLY the changed artifacts.
    pub incremental_download_bytes: u64,
}

/// Resolved local paths of boot artifacts for an installed image (either a bootable `x86_64`
/// `.iso` or a 4-file direct-boot `EROFS` bundle).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledBootFiles {
    pub kernel_path: PathBuf,
    pub initrd_path: PathBuf,
    pub system_erofs_path: PathBuf,
    pub vendor_erofs_path: PathBuf,
    /// Present when the installed image boots from a single `x86_64` Android `.iso`
    /// (e.g. Bliss OS FOSS) paired with a persistent `userdata.qcow2` disk.
    pub boot_iso_path: Option<PathBuf>,
}

/// Production [`ImageManager`] backed by `reqwest` (`rustls`), streaming `zstd`, and `SHA-256`.
#[derive(Clone)]
pub struct HttpImageManager {
    paths: CosmoDroidPaths,
    catalog_url: String,
    allow_embedded_fallback: bool,
    client: Client,
}

impl HttpImageManager {
    /// Creates an [`HttpImageManager`] using `COSMODROID_IMAGE_CATALOG` or [`DEFAULT_CATALOG_URL`].
    pub fn new(paths: CosmoDroidPaths) -> Result<Self, ImageError> {
        let (catalog_url, allow_embedded_fallback) = match std::env::var(CATALOG_URL_ENV) {
            Ok(custom) if !custom.trim().is_empty() => (custom, false),
            _ => (DEFAULT_CATALOG_URL.to_string(), true),
        };
        let mut mgr = Self::with_catalog_url(paths, catalog_url)?;
        mgr.allow_embedded_fallback = allow_embedded_fallback;
        Ok(mgr)
    }

    /// Creates an [`HttpImageManager`] pointed at an explicit HTTP(S) or local JSON catalog path.
    pub fn with_catalog_url(
        paths: CosmoDroidPaths,
        catalog_url: impl Into<String>,
    ) -> Result<Self, ImageError> {
        let client = Client::builder()
            .user_agent(format!("CosmoDroid/{}", cosmodroid_core::APP_VERSION))
            .connect_timeout(HTTP_CONNECT_TIMEOUT)
            .read_timeout(HTTP_READ_TIMEOUT)
            .build()
            .map_err(|e| ImageError::Http(e.to_string()))?;

        Ok(Self {
            paths,
            catalog_url: catalog_url.into(),
            allow_embedded_fallback: false,
            client,
        })
    }

    /// Fetches available image manifests filtered to a specific [`ImageChannel`].
    pub async fn fetch_catalog_for_channel(
        &self,
        channel: ImageChannel,
    ) -> Result<Vec<ImageManifest>, ImageError> {
        let all = self.fetch_catalog().await?;
        Ok(all.into_iter().filter(|m| m.channel == channel).collect())
    }

    /// Checks all locally installed images against the remote catalog for `channel`,
    /// returning incremental delta metadata showing which artifacts changed.
    pub async fn check_image_updates(
        &self,
        channel: ImageChannel,
    ) -> Result<Vec<ImageUpdateInfo>, ImageError> {
        let installed = self.list_installed_manifests()?;
        if installed.is_empty() {
            return Ok(Vec::new());
        }
        let remote = self.fetch_catalog_for_channel(channel).await?;
        let mut updates = Vec::new();

        for local in &installed {
            let Some(candidate) = remote.iter().find(|r| r.id == local.id) else {
                continue;
            };
            let (changed_artifacts, incremental_download_bytes) =
                compute_artifact_delta(local, candidate);
            if candidate.release_version > local.release_version
                || (!changed_artifacts.is_empty()
                    && candidate.release_version >= local.release_version)
            {
                updates.push(ImageUpdateInfo {
                    image_id: local.id.clone(),
                    installed_version: local.release_version.clone(),
                    available_version: candidate.release_version.clone(),
                    channel: candidate.channel,
                    changed_artifacts,
                    incremental_download_bytes,
                });
            }
        }

        updates.sort_by(|a, b| a.image_id.cmp(&b.image_id));
        Ok(updates)
    }

    /// Removes a locally installed Android image directory from disk.
    ///
    /// Callers managing VM instances should verify no instance references `image_id` first.
    pub fn remove_image(&self, image_id: &str) -> Result<bool, ImageError> {
        let dir = self.paths.image_dir(image_id);
        if !dir.exists() {
            return Ok(false);
        }
        std::fs::remove_dir_all(&dir).map_err(|source| ImageError::Io { path: dir, source })?;
        Ok(true)
    }

    /// Lists all locally installed images by scanning `images/*/manifest.json`.
    pub fn list_installed_manifests(&self) -> Result<Vec<ImageManifest>, ImageError> {
        let root = self.paths.images_dir();
        if !root.exists() {
            return Ok(Vec::new());
        }

        let mut manifests = Vec::new();
        let entries = std::fs::read_dir(&root).map_err(|source| ImageError::Io {
            path: root.clone(),
            source,
        })?;

        for entry in entries.flatten() {
            let manifest_path = entry.path().join("manifest.json");
            if manifest_path.is_file() {
                let raw =
                    std::fs::read_to_string(&manifest_path).map_err(|source| ImageError::Io {
                        path: manifest_path.clone(),
                        source,
                    })?;
                let parsed: ImageManifest =
                    serde_json::from_str(&raw).map_err(|e| ImageError::ManifestParse {
                        path: manifest_path,
                        reason: e.to_string(),
                    })?;
                manifests.push(parsed);
            }
        }

        manifests.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(manifests)
    }

    /// Loads the saved `manifest.json` for a specific installed image ID.
    pub fn load_installed_manifest(&self, image_id: &str) -> Result<ImageManifest, ImageError> {
        let manifest_path = self.paths.image_dir(image_id).join("manifest.json");
        if !manifest_path.is_file() {
            return Err(ImageError::ImageNotInstalled(image_id.to_string()));
        }
        let raw = std::fs::read_to_string(&manifest_path).map_err(|source| ImageError::Io {
            path: manifest_path.clone(),
            source,
        })?;
        serde_json::from_str(&raw).map_err(|e| ImageError::ManifestParse {
            path: manifest_path,
            reason: e.to_string(),
        })
    }

    /// Resolves boot files for an installed image: either a single bootable `x86_64` `.iso`
    /// (`ArtifactRole::BootIso`) or the four direct-boot `EROFS` artifacts (`kernel`, `initrd`,
    /// `system.erofs`, `vendor.erofs`).
    pub fn resolve_boot_files(&self, image_id: &str) -> Result<InstalledBootFiles, ImageError> {
        let manifest = self.load_installed_manifest(image_id)?;
        let dir = self.paths.image_dir(image_id);

        if let Some(iso_artifact) = manifest
            .artifacts
            .iter()
            .find(|a| a.role == ArtifactRole::BootIso)
        {
            let iso_path = dir.join(&iso_artifact.filename);
            if !iso_path.is_file() {
                return Err(ImageError::MissingArtifact(iso_path));
            }
            return Ok(InstalledBootFiles {
                kernel_path: PathBuf::new(),
                initrd_path: PathBuf::new(),
                system_erofs_path: PathBuf::new(),
                vendor_erofs_path: PathBuf::new(),
                boot_iso_path: Some(iso_path),
            });
        }

        let find_role = |role: ArtifactRole| -> Result<PathBuf, ImageError> {
            let artifact = manifest
                .artifacts
                .iter()
                .find(|a| a.role == role)
                .ok_or_else(|| ImageError::IncompleteManifest {
                    image_id: image_id.to_string(),
                    missing_role: format!("{role:?}"),
                })?;
            let path = dir.join(&artifact.filename);
            if !path.is_file() {
                return Err(ImageError::MissingArtifact(path));
            }
            Ok(path)
        };

        Ok(InstalledBootFiles {
            kernel_path: find_role(ArtifactRole::BootKernel)?,
            initrd_path: find_role(ArtifactRole::Initrd)?,
            system_erofs_path: find_role(ArtifactRole::SystemErofs)?,
            vendor_erofs_path: find_role(ArtifactRole::VendorErofs)?,
            boot_iso_path: None,
        })
    }

    /// Downloads, decompresses (`.zst`), and SHA-256 verifies every artifact in `manifest`,
    /// streaming progress updates to `progress_tx` if provided.
    pub async fn install_image_with_progress(
        &self,
        manifest: &ImageManifest,
        progress_tx: Option<mpsc::UnboundedSender<DownloadProgress>>,
    ) -> Result<PathBuf, ImageError> {
        let image_dir = self.paths.image_dir(&manifest.id);
        let downloads_dir = self.paths.downloads_dir();
        tokio::fs::create_dir_all(&image_dir)
            .await
            .map_err(|source| ImageError::Io {
                path: image_dir.clone(),
                source,
            })?;
        tokio::fs::create_dir_all(&downloads_dir)
            .await
            .map_err(|source| ImageError::Io {
                path: downloads_dir.clone(),
                source,
            })?;

        for artifact in &manifest.artifacts {
            let final_path = image_dir.join(&artifact.filename);
            let expected_hash = artifact.sha256.to_ascii_lowercase();

            if final_path.is_file()
                && compute_sha256_file(&final_path).await.ok().as_deref()
                    == Some(expected_hash.as_str())
            {
                info!(
                    image_id = %manifest.id,
                    file = %artifact.filename,
                    "artifact already installed and verified; skipping download"
                );
                emit_progress(
                    progress_tx.as_ref(),
                    &artifact.filename,
                    artifact.compressed_bytes,
                    artifact.compressed_bytes,
                );
                continue;
            }

            self.download_and_verify_artifact(
                &manifest.id,
                artifact,
                &downloads_dir,
                &final_path,
                progress_tx.as_ref(),
            )
            .await?;
        }

        // Persist manifest.json atomically only after every artifact passed SHA-256 verification
        let manifest_path = image_dir.join("manifest.json");
        let manifest_tmp = image_dir.join("manifest.json.tmp");
        let serialized =
            serde_json::to_string_pretty(manifest).map_err(|e| ImageError::ManifestParse {
                path: manifest_path.clone(),
                reason: e.to_string(),
            })?;
        tokio::fs::write(&manifest_tmp, serialized)
            .await
            .map_err(|source| ImageError::Io {
                path: manifest_tmp.clone(),
                source,
            })?;
        tokio::fs::rename(&manifest_tmp, &manifest_path)
            .await
            .map_err(|source| ImageError::Io {
                path: manifest_path,
                source,
            })?;

        Ok(image_dir)
    }

    /// Downloads a standalone bootable `x86_64` Android `.iso` directly from any HTTP(S) URL
    /// with automatic `Range` resume retries, computes its `SHA-256`, and registers it locally.
    pub async fn install_iso_from_url(
        &self,
        url: &str,
        progress_tx: Option<mpsc::UnboundedSender<DownloadProgress>>,
    ) -> Result<ImageManifest, ImageError> {
        let trimmed = url.trim();
        let filename = derive_iso_filename_from_url(trimmed);
        let stem = Path::new(&filename)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("custom-android-iso");
        let slug = sanitize_slug(stem);

        let image_dir = self.paths.image_dir(&slug);
        let downloads_dir = self.paths.downloads_dir();
        tokio::fs::create_dir_all(&image_dir)
            .await
            .map_err(|source| ImageError::Io {
                path: image_dir.clone(),
                source,
            })?;
        tokio::fs::create_dir_all(&downloads_dir)
            .await
            .map_err(|source| ImageError::Io {
                path: downloads_dir.clone(),
                source,
            })?;

        let probe_artifact = ImageArtifact {
            role: ArtifactRole::BootIso,
            filename: filename.clone(),
            download_url: trimmed.to_string(),
            mirror_urls: Vec::new(),
            sha256: String::new(),
            compressed_bytes: 0,
            uncompressed_bytes: 0,
        };
        let part_path = downloads_dir.join(format!("{slug}-{filename}.part"));
        self.download_with_retries(&probe_artifact, &part_path, progress_tx.as_ref())
            .await?;

        let final_path = image_dir.join(&filename);
        move_file_with_fallback(&part_path, &final_path).await?;
        let size_bytes = tokio::fs::metadata(&final_path)
            .await
            .map_err(|source| ImageError::Io {
                path: final_path.clone(),
                source,
            })?
            .len();
        let sha256 = compute_sha256_file(&final_path).await?;

        let manifest = ImageManifest {
            id: slug,
            name: format!("Custom Android ISO ({stem})"),
            android_api_level: 33,
            android_version: "13".into(),
            release_version: Version::new(1, 0, 0),
            channel: ImageChannel::Stable,
            primary_abi: cosmodroid_core::AndroidAbi::X86_64,
            supports_16k_pages: false,
            published_at: chrono::Utc::now(),
            artifacts: vec![ImageArtifact {
                role: ArtifactRole::BootIso,
                filename,
                download_url: trimmed.to_string(),
                mirror_urls: Vec::new(),
                sha256,
                compressed_bytes: size_bytes,
                uncompressed_bytes: size_bytes,
            }],
        };

        let manifest_path = image_dir.join("manifest.json");
        let manifest_tmp = image_dir.join("manifest.json.tmp");
        let serialized =
            serde_json::to_string_pretty(&manifest).map_err(|e| ImageError::ManifestParse {
                path: manifest_path.clone(),
                reason: e.to_string(),
            })?;
        tokio::fs::write(&manifest_tmp, serialized)
            .await
            .map_err(|source| ImageError::Io {
                path: manifest_tmp.clone(),
                source,
            })?;
        tokio::fs::rename(&manifest_tmp, &manifest_path)
            .await
            .map_err(|source| ImageError::Io {
                path: manifest_path,
                source,
            })?;
        Ok(manifest)
    }

    async fn download_and_verify_artifact(
        &self,
        image_id: &str,
        artifact: &ImageArtifact,
        downloads_dir: &Path,
        final_path: &Path,
        progress_tx: Option<&mpsc::UnboundedSender<DownloadProgress>>,
    ) -> Result<(), ImageError> {
        let part_path = downloads_dir.join(format!("{image_id}-{}.part", artifact.filename));
        let staging_path = final_path.with_extension("staging");

        self.download_with_retries(artifact, &part_path, progress_tx)
            .await?;

        let is_zstd = Path::new(&artifact.download_url)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zst"));

        if is_zstd {
            decompress_zstd_file(&part_path, &staging_path).await?;
            let _ = tokio::fs::remove_file(&part_path).await;
        } else {
            move_file_with_fallback(&part_path, &staging_path).await?;
        }

        let actual = compute_sha256_file(&staging_path).await?;
        let expected = artifact.sha256.to_ascii_lowercase();
        if actual != expected {
            warn!(
                file = %artifact.filename,
                expected = %expected,
                actual = %actual,
                "SHA-256 verification failed; removing corrupted staging artifact"
            );
            let _ = tokio::fs::remove_file(&staging_path).await;
            return Err(ImageError::ChecksumMismatch {
                filename: artifact.filename.clone(),
                expected,
                actual,
            });
        }

        tokio::fs::rename(&staging_path, final_path)
            .await
            .map_err(|source| ImageError::Io {
                path: final_path.to_path_buf(),
                source,
            })?;
        Ok(())
    }

    async fn download_with_retries(
        &self,
        artifact: &ImageArtifact,
        part_path: &Path,
        progress_tx: Option<&mpsc::UnboundedSender<DownloadProgress>>,
    ) -> Result<(), ImageError> {
        let urls = artifact.candidate_urls();
        let mut last_err = None;
        for attempt in 0..MAX_DOWNLOAD_ATTEMPTS {
            let url = urls[attempt % urls.len()];
            match self
                .stream_download(url, part_path, artifact, progress_tx)
                .await
            {
                Ok(()) => return Ok(()),
                Err(err) => {
                    warn!(
                        file = %artifact.filename,
                        url,
                        attempt = attempt + 1,
                        max_attempts = MAX_DOWNLOAD_ATTEMPTS,
                        error = %err,
                        "download attempt failed; retrying with Range resume / next mirror"
                    );
                    last_err = Some(err);
                    if attempt + 1 < MAX_DOWNLOAD_ATTEMPTS {
                        let delay_secs = u64::try_from(attempt + 1).unwrap_or(5).min(5);
                        tokio::time::sleep(Duration::from_secs(delay_secs)).await;
                    }
                }
            }
        }
        Err(last_err.unwrap_or_else(|| ImageError::Http("all download attempts failed".into())))
    }

    async fn stream_download(
        &self,
        url: &str,
        part_path: &Path,
        artifact: &ImageArtifact,
        progress_tx: Option<&mpsc::UnboundedSender<DownloadProgress>>,
    ) -> Result<(), ImageError> {
        let existing_len = tokio::fs::metadata(part_path).await.map_or(0, |m| m.len());

        let mut req = self.client.get(url);
        if existing_len > 0 {
            req = req.header(RANGE, format!("bytes={existing_len}-"));
        }

        let resp = req
            .send()
            .await
            .map_err(|e| ImageError::Http(e.to_string()))?;

        if resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("text/html"))
        {
            return Err(ImageError::Http(format!(
                "mirror returned HTML page instead of binary image for {url}"
            )));
        }

        let (mut file, mut downloaded) = match resp.status() {
            StatusCode::PARTIAL_CONTENT if existing_len > 0 => {
                let f = tokio::fs::OpenOptions::new()
                    .append(true)
                    .open(part_path)
                    .await
                    .map_err(|source| ImageError::Io {
                        path: part_path.to_path_buf(),
                        source,
                    })?;
                (f, existing_len)
            }
            StatusCode::OK => {
                let f =
                    tokio::fs::File::create(part_path)
                        .await
                        .map_err(|source| ImageError::Io {
                            path: part_path.to_path_buf(),
                            source,
                        })?;
                (f, 0u64)
            }
            StatusCode::RANGE_NOT_SATISFIABLE if existing_len > 0 => {
                if artifact.compressed_bytes > 0 && existing_len == artifact.compressed_bytes {
                    return Ok(());
                }
                let _ = tokio::fs::remove_file(part_path).await;
                return Err(ImageError::Http(format!(
                    "stale partial download reset after HTTP 416 from {url}"
                )));
            }
            other => {
                return Err(ImageError::Http(format!(
                    "unexpected HTTP status {other} fetching {url}"
                )));
            }
        };

        let total_bytes = resp
            .content_length()
            .map_or(artifact.compressed_bytes, |len| downloaded + len);

        emit_progress(progress_tx, &artifact.filename, downloaded, total_bytes);
        let mut last_emit = Instant::now();
        let emit_interval = Duration::from_millis(200);

        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = match chunk {
                Ok(bytes) => bytes,
                Err(e) => {
                    let _ = file.flush().await;
                    return Err(ImageError::Http(e.to_string()));
                }
            };
            file.write_all(&chunk)
                .await
                .map_err(|source| ImageError::Io {
                    path: part_path.to_path_buf(),
                    source,
                })?;
            downloaded = downloaded.saturating_add(chunk.len() as u64);
            if downloaded >= total_bytes || last_emit.elapsed() >= emit_interval {
                emit_progress(progress_tx, &artifact.filename, downloaded, total_bytes);
                last_emit = Instant::now();
            }
        }

        emit_progress(progress_tx, &artifact.filename, downloaded, total_bytes);
        file.flush().await.map_err(|source| ImageError::Io {
            path: part_path.to_path_buf(),
            source,
        })?;
        Ok(())
    }
}

#[async_trait]
impl ImageManager for HttpImageManager {
    async fn fetch_catalog(&self) -> Result<Vec<ImageManifest>, ImageError> {
        let fetched = if self.catalog_url.starts_with("http://")
            || self.catalog_url.starts_with("https://")
        {
            match self.client.get(&self.catalog_url).send().await {
                Ok(resp) if resp.status().is_success() => resp
                    .text()
                    .await
                    .map_err(|e| ImageError::Http(e.to_string())),
                Ok(resp) => Err(ImageError::Http(format!(
                    "catalog request failed with HTTP {}",
                    resp.status()
                ))),
                Err(e) => Err(ImageError::Http(e.to_string())),
            }
        } else {
            let local_path = self
                .catalog_url
                .strip_prefix("file://")
                .unwrap_or(&self.catalog_url);
            tokio::fs::read_to_string(local_path)
                .await
                .map_err(|source| ImageError::Io {
                    path: PathBuf::from(local_path),
                    source,
                })
        };

        let raw = match fetched {
            Ok(body) => body,
            Err(err) if self.allow_embedded_fallback => {
                warn!(
                    catalog_url = %self.catalog_url,
                    error = %err,
                    "failed to fetch remote image catalog; falling back to embedded catalog"
                );
                EMBEDDED_FALLBACK_CATALOG_JSON.to_string()
            }
            Err(err) => return Err(err),
        };

        let catalog: ImageCatalog =
            serde_json::from_str(&raw).map_err(|e| ImageError::ManifestParse {
                path: PathBuf::from(&self.catalog_url),
                reason: e.to_string(),
            })?;
        Ok(catalog.images)
    }

    async fn ensure_image_installed(
        &self,
        manifest: &ImageManifest,
    ) -> Result<PathBuf, ImageError> {
        self.install_image_with_progress(manifest, None).await
    }
}

fn compute_artifact_delta(local: &ImageManifest, remote: &ImageManifest) -> (Vec<String>, u64) {
    let mut changed = Vec::new();
    let mut download_bytes = 0u64;

    for artifact in &remote.artifacts {
        let unchanged = local.artifacts.iter().any(|existing| {
            existing.filename == artifact.filename
                && existing.sha256.eq_ignore_ascii_case(&artifact.sha256)
        });
        if !unchanged {
            changed.push(artifact.filename.clone());
            download_bytes = download_bytes.saturating_add(artifact.compressed_bytes);
        }
    }

    (changed, download_bytes)
}

fn emit_progress(
    tx: Option<&mpsc::UnboundedSender<DownloadProgress>>,
    filename: &str,
    downloaded_bytes: u64,
    total_bytes: u64,
) {
    if let Some(sender) = tx {
        let _ = sender.send(DownloadProgress {
            artifact_filename: filename.to_string(),
            downloaded_bytes,
            total_bytes,
        });
    }
}

async fn move_file_with_fallback(src: &Path, dst: &Path) -> Result<(), ImageError> {
    if tokio::fs::rename(src, dst).await.is_ok() {
        return Ok(());
    }
    tokio::fs::copy(src, dst)
        .await
        .map_err(|source| ImageError::Io {
            path: dst.to_path_buf(),
            source,
        })?;
    let _ = tokio::fs::remove_file(src).await;
    Ok(())
}

fn derive_iso_filename_from_url(url: &str) -> String {
    let without_query = url.split(['?', '#']).next().unwrap_or(url);
    for seg in without_query.rsplit('/') {
        if Path::new(seg)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("iso"))
            && seg.len() > 4
        {
            return seg.to_string();
        }
    }
    "custom-android.iso".into()
}

fn sanitize_slug(raw: &str) -> String {
    let mut slug = String::with_capacity(raw.len());
    let mut prev_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "custom-android-iso".into()
    } else {
        trimmed
    }
}

async fn decompress_zstd_file(src: &Path, dst: &Path) -> Result<(), ImageError> {
    let src_path = src.to_path_buf();
    let dst_path = dst.to_path_buf();
    tokio::task::spawn_blocking(move || -> Result<(), ImageError> {
        let input = File::open(&src_path).map_err(|source| ImageError::Io {
            path: src_path.clone(),
            source,
        })?;
        let output = File::create(&dst_path).map_err(|source| ImageError::Io {
            path: dst_path.clone(),
            source,
        })?;
        zstd::stream::copy_decode(input, output).map_err(|e| ImageError::Decompress {
            path: src_path,
            reason: e.to_string(),
        })
    })
    .await
    .map_err(|e| ImageError::Decompress {
        path: src.to_path_buf(),
        reason: e.to_string(),
    })?
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use chrono::Utc;
    use cosmodroid_core::{AndroidAbi, ImageChannel};
    use semver::Version;
    use sha2::{Digest, Sha256};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use uuid::Uuid;

    async fn spawn_mock_http_server(
        routes: Vec<(String, Vec<u8>)>,
    ) -> (String, Arc<tokio::sync::Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(tokio::sync::Mutex::new(Vec::new()));
        let hits_clone = Arc::clone(&hits);

        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let routes = routes.clone();
                let hits_inner = Arc::clone(&hits_clone);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let Ok(n) = stream.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let req_path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");
                    hits_inner.lock().await.push(req_path.to_string());

                    if let Some((_, body)) = routes.iter().find(|(p, _)| p == req_path) {
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(header.as_bytes()).await;
                        let _ = stream.write_all(body).await;
                    } else {
                        let _ = stream
                            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                    }
                });
            }
        });

        (format!("http://{addr}"), hits)
    }

    #[tokio::test]
    async fn downloads_decompresses_zstd_verifies_sha256_and_persists_manifest() {
        let system_plain = b"cosmodroid-erofs-system-image-payload".repeat(256);
        let system_zst = zstd::stream::encode_all(system_plain.as_slice(), 3).unwrap();
        let system_hash = hex::encode(Sha256::digest(&system_plain));

        let kernel_plain = b"cosmodroid-virtio-kernel-bytes".to_vec();
        let kernel_hash = hex::encode(Sha256::digest(&kernel_plain));

        let (base_url, _hits) = spawn_mock_http_server(vec![
            ("/system.erofs.zst".into(), system_zst.clone()),
            ("/vmlinuz".into(), kernel_plain.clone()),
        ])
        .await;

        let root = std::env::temp_dir().join(format!("cosmodroid-dl-{}", Uuid::new_v4()));
        let paths = CosmoDroidPaths::under_root(&root);
        let mgr =
            HttpImageManager::with_catalog_url(paths.clone(), format!("{base_url}/catalog.json"))
                .unwrap();

        let manifest = ImageManifest {
            id: "aosp-15-test".into(),
            name: "AOSP 15 Test".into(),
            android_api_level: 35,
            android_version: "15".into(),
            release_version: Version::new(0, 1, 0),
            channel: ImageChannel::Stable,
            primary_abi: AndroidAbi::X86_64,
            supports_16k_pages: true,
            published_at: Utc::now(),
            artifacts: vec![
                ImageArtifact {
                    role: ArtifactRole::SystemErofs,
                    filename: "system.erofs".into(),
                    download_url: format!("{base_url}/system.erofs.zst"),
                    mirror_urls: Vec::new(),
                    sha256: system_hash,
                    compressed_bytes: system_zst.len() as u64,
                    uncompressed_bytes: system_plain.len() as u64,
                },
                ImageArtifact {
                    role: ArtifactRole::BootKernel,
                    filename: "vmlinuz".into(),
                    download_url: format!("{base_url}/vmlinuz"),
                    mirror_urls: Vec::new(),
                    sha256: kernel_hash,
                    compressed_bytes: kernel_plain.len() as u64,
                    uncompressed_bytes: kernel_plain.len() as u64,
                },
            ],
        };

        let (tx, mut rx) = mpsc::unbounded_channel();
        let installed_dir = mgr
            .install_image_with_progress(&manifest, Some(tx))
            .await
            .unwrap();
        assert!(installed_dir.join("system.erofs").is_file());
        assert!(installed_dir.join("vmlinuz").is_file());
        assert!(installed_dir.join("manifest.json").is_file());
        assert!(rx.try_recv().is_ok());

        let installed = mgr.list_installed_manifests().unwrap();
        assert_eq!(installed.len(), 1);
        assert_eq!(installed[0].id, "aosp-15-test");

        // Second run must succeed immediately by verifying already-installed files
        let _ = mgr.ensure_image_installed(&manifest).await.unwrap();

        // Tampered checksum must fail cleanly and never leave a broken file behind
        let mut bad_manifest = manifest.clone();
        bad_manifest.id = "aosp-15-corrupt".into();
        bad_manifest.artifacts[0].sha256 = "0".repeat(64);
        let err = mgr.ensure_image_installed(&bad_manifest).await.unwrap_err();
        assert!(matches!(err, ImageError::ChecksumMismatch { .. }));

        assert!(mgr.remove_image("aosp-15-test").unwrap());
        assert!(!mgr.remove_image("aosp-15-test").unwrap());

        let _ = tokio::fs::remove_dir_all(&root).await;
    }

    #[tokio::test]
    async fn incremental_update_skips_unchanged_system_erofs_and_downloads_only_new_kernel() {
        let system_plain = b"unchanged-large-system-erofs-partition".repeat(64);
        let system_hash = hex::encode(Sha256::digest(&system_plain));
        let kernel_v1 = b"kernel-v1".to_vec();
        let kernel_v1_hash = hex::encode(Sha256::digest(&kernel_v1));
        let kernel_v2 = b"kernel-v2-patched-virtio".to_vec();
        let kernel_v2_hash = hex::encode(Sha256::digest(&kernel_v2));

        let (base_url, hits) = spawn_mock_http_server(vec![
            ("/system.erofs".into(), system_plain.clone()),
            ("/vmlinuz-v1".into(), kernel_v1.clone()),
            ("/vmlinuz-v2".into(), kernel_v2.clone()),
        ])
        .await;

        let root = std::env::temp_dir().join(format!("cosmodroid-inc-{}", Uuid::new_v4()));
        let paths = CosmoDroidPaths::under_root(&root);
        let catalog_path = root.join("catalog.json");

        let v1_manifest = ImageManifest {
            id: "aosp-15-x86_64".into(),
            name: "AOSP 15".into(),
            android_api_level: 35,
            android_version: "15".into(),
            release_version: Version::new(0, 5, 0),
            channel: ImageChannel::Stable,
            primary_abi: AndroidAbi::X86_64,
            supports_16k_pages: true,
            published_at: Utc::now(),
            artifacts: vec![
                ImageArtifact {
                    role: ArtifactRole::SystemErofs,
                    filename: "system.erofs".into(),
                    download_url: format!("{base_url}/system.erofs"),
                    mirror_urls: Vec::new(),
                    sha256: system_hash.clone(),
                    compressed_bytes: system_plain.len() as u64,
                    uncompressed_bytes: system_plain.len() as u64,
                },
                ImageArtifact {
                    role: ArtifactRole::BootKernel,
                    filename: "vmlinuz".into(),
                    download_url: format!("{base_url}/vmlinuz-v1"),
                    mirror_urls: Vec::new(),
                    sha256: kernel_v1_hash,
                    compressed_bytes: kernel_v1.len() as u64,
                    uncompressed_bytes: kernel_v1.len() as u64,
                },
            ],
        };

        let mut v2_manifest = v1_manifest.clone();
        v2_manifest.release_version = Version::new(0, 5, 1);
        v2_manifest.artifacts[1] = ImageArtifact {
            role: ArtifactRole::BootKernel,
            filename: "vmlinuz".into(),
            download_url: format!("{base_url}/vmlinuz-v2"),
            mirror_urls: Vec::new(),
            sha256: kernel_v2_hash,
            compressed_bytes: kernel_v2.len() as u64,
            uncompressed_bytes: kernel_v2.len() as u64,
        };

        let catalog = ImageCatalog {
            schema_version: 1,
            images: vec![v2_manifest.clone()],
        };
        tokio::fs::create_dir_all(&root).await.unwrap();
        tokio::fs::write(&catalog_path, serde_json::to_vec(&catalog).unwrap())
            .await
            .unwrap();

        let mgr = HttpImageManager::with_catalog_url(
            paths.clone(),
            catalog_path.to_string_lossy().to_string(),
        )
        .unwrap();

        mgr.ensure_image_installed(&v1_manifest).await.unwrap();
        let updates = mgr.check_image_updates(ImageChannel::Stable).await.unwrap();
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].changed_artifacts, vec!["vmlinuz".to_string()]);
        assert_eq!(
            updates[0].incremental_download_bytes,
            kernel_v2.len() as u64
        );

        let beta_updates = mgr.check_image_updates(ImageChannel::Beta).await.unwrap();
        assert_eq!(beta_updates.len(), 0);

        // Apply incremental update: system.erofs MUST NOT be fetched a second time.
        mgr.ensure_image_installed(&v2_manifest).await.unwrap();

        let requested = hits.lock().await;
        let system_hits = requested
            .iter()
            .filter(|p| p.as_str() == "/system.erofs")
            .count();
        let v2_hits = requested
            .iter()
            .filter(|p| p.as_str() == "/vmlinuz-v2")
            .count();
        assert_eq!(system_hits, 1);
        assert_eq!(v2_hits, 1);

        let _ = tokio::fs::remove_dir_all(&root).await;
    }

    #[tokio::test]
    async fn parses_repo_catalog_and_downloads_boot_iso_manifest() {
        let repo_catalog = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../images/catalog.json");
        let root = std::env::temp_dir().join(format!("cosmodroid-iso-cat-{}", Uuid::new_v4()));
        let paths = CosmoDroidPaths::under_root(&root);

        let cat_mgr = HttpImageManager::with_catalog_url(
            paths.clone(),
            repo_catalog.to_string_lossy().to_string(),
        )
        .unwrap();
        let catalog = cat_mgr.fetch_catalog().await.unwrap();
        let default_img = catalog
            .iter()
            .find(|m| m.id == DEFAULT_IMAGE_ID)
            .expect("repository catalog must include DEFAULT_IMAGE_ID");
        assert_eq!(default_img.channel, ImageChannel::Stable);
        assert!(default_img.artifacts[0].mirror_urls.len() >= 3);
        assert!(
            default_img
                .artifacts
                .iter()
                .any(|a| a.role == ArtifactRole::BootIso)
        );

        let iso_payload = b"cosmodroid-mock-bliss-os-iso-image".repeat(64);
        let iso_hash = hex::encode(Sha256::digest(&iso_payload));
        let (base_url, hits) =
            spawn_mock_http_server(vec![("/mirror-ok/bliss.iso".into(), iso_payload.clone())])
                .await;

        // Primary URL 404s -> downloader must automatically fail over to mirror_urls[0]
        let mut test_manifest = default_img.clone();
        test_manifest.artifacts[0].download_url = format!("{base_url}/broken-primary.iso");
        test_manifest.artifacts[0].mirror_urls = vec![format!("{base_url}/mirror-ok/bliss.iso")];
        test_manifest.artifacts[0].sha256 = iso_hash;
        test_manifest.artifacts[0].compressed_bytes = iso_payload.len() as u64;
        test_manifest.artifacts[0].uncompressed_bytes = iso_payload.len() as u64;

        cat_mgr
            .ensure_image_installed(&test_manifest)
            .await
            .unwrap();
        let boot = cat_mgr.resolve_boot_files(DEFAULT_IMAGE_ID).unwrap();
        assert!(boot.boot_iso_path.as_deref().is_some_and(Path::is_file));
        assert!(
            hits.lock()
                .await
                .iter()
                .any(|p| p == "/mirror-ok/bliss.iso")
        );

        // Also verify direct custom ISO URL installation
        let custom = cat_mgr
            .install_iso_from_url(&format!("{base_url}/mirror-ok/bliss.iso"), None)
            .await
            .unwrap();
        assert_eq!(custom.id, "bliss");
        assert!(
            cat_mgr
                .resolve_boot_files("bliss")
                .unwrap()
                .boot_iso_path
                .is_some()
        );

        let _ = tokio::fs::remove_dir_all(&root).await;
    }
}
