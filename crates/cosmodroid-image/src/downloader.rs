//! Streaming HTTP image catalog & downloader with `Range` resume, `zstd` decompression,
//! and strict SHA-256 verification before atomic installation.

use std::fs::File;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use cosmodroid_core::{ArtifactRole, CosmoDroidPaths, ImageArtifact, ImageManifest};
use futures_util::StreamExt;
use reqwest::header::RANGE;
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;
use tracing::{info, warn};

use crate::{DownloadProgress, ImageError, ImageManager, compute_sha256_file};

/// Default remote catalog URL for official `CosmoDroid` `EROFS` releases.
pub const DEFAULT_CATALOG_URL: &str = "https://releases.cosmodroid.org/images/v1/catalog.json";

/// Optional environment variable overriding [`DEFAULT_CATALOG_URL`] for local mirrors or testing.
pub const CATALOG_URL_ENV: &str = "COSMODROID_IMAGE_CATALOG";

/// Wire structure of a remote image catalog JSON document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageCatalog {
    pub schema_version: u32,
    pub images: Vec<ImageManifest>,
}

/// Resolved local paths of the four core boot artifacts for an installed image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledBootFiles {
    pub kernel_path: PathBuf,
    pub initrd_path: PathBuf,
    pub system_erofs_path: PathBuf,
    pub vendor_erofs_path: PathBuf,
}

/// Production [`ImageManager`] backed by `reqwest` (`rustls`), streaming `zstd`, and `SHA-256`.
#[derive(Clone)]
pub struct HttpImageManager {
    paths: CosmoDroidPaths,
    catalog_url: String,
    client: Client,
}

impl HttpImageManager {
    /// Creates an [`HttpImageManager`] using `COSMODROID_IMAGE_CATALOG` or [`DEFAULT_CATALOG_URL`].
    pub fn new(paths: CosmoDroidPaths) -> Result<Self, ImageError> {
        let catalog_url =
            std::env::var(CATALOG_URL_ENV).unwrap_or_else(|_| DEFAULT_CATALOG_URL.to_string());
        Self::with_catalog_url(paths, catalog_url)
    }

    /// Creates an [`HttpImageManager`] pointed at an explicit HTTP(S) or local JSON catalog path.
    pub fn with_catalog_url(
        paths: CosmoDroidPaths,
        catalog_url: impl Into<String>,
    ) -> Result<Self, ImageError> {
        let client = Client::builder()
            .user_agent(concat!("CosmoDroid/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| ImageError::Http(e.to_string()))?;

        Ok(Self {
            paths,
            catalog_url: catalog_url.into(),
            client,
        })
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

    /// Resolves `kernel`, `initrd`, `system.erofs`, and `vendor.erofs` paths for an installed image.
    pub fn resolve_boot_files(&self, image_id: &str) -> Result<InstalledBootFiles, ImageError> {
        let manifest = self.load_installed_manifest(image_id)?;
        let dir = self.paths.image_dir(image_id);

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

        self.stream_download(&artifact.download_url, &part_path, artifact, progress_tx)
            .await?;

        let is_zstd = Path::new(&artifact.download_url)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zst"));

        if is_zstd {
            decompress_zstd_file(&part_path, &staging_path).await?;
            let _ = tokio::fs::remove_file(&part_path).await;
        } else {
            tokio::fs::rename(&part_path, &staging_path)
                .await
                .map_err(|source| ImageError::Io {
                    path: staging_path.clone(),
                    source,
                })?;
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
                // Local .part is already complete (or oversized); re-verify or clean up on caller
                return Ok(());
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

        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| ImageError::Http(e.to_string()))?;
            file.write_all(&chunk)
                .await
                .map_err(|source| ImageError::Io {
                    path: part_path.to_path_buf(),
                    source,
                })?;
            downloaded = downloaded.saturating_add(chunk.len() as u64);
            emit_progress(progress_tx, &artifact.filename, downloaded, total_bytes);
        }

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
        let raw = if self.catalog_url.starts_with("http://")
            || self.catalog_url.starts_with("https://")
        {
            let resp = self
                .client
                .get(&self.catalog_url)
                .send()
                .await
                .map_err(|e| ImageError::Http(e.to_string()))?;
            if !resp.status().is_success() {
                return Err(ImageError::Http(format!(
                    "catalog request failed with HTTP {}",
                    resp.status()
                )));
            }
            resp.text()
                .await
                .map_err(|e| ImageError::Http(e.to_string()))?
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
                })?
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
    use super::*;
    use chrono::Utc;
    use cosmodroid_core::{AndroidAbi, ImageChannel};
    use semver::Version;
    use sha2::{Digest, Sha256};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use uuid::Uuid;

    async fn spawn_mock_http_server(routes: Vec<(String, Vec<u8>)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let routes = routes.clone();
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

        format!("http://{addr}")
    }

    #[tokio::test]
    async fn downloads_decompresses_zstd_verifies_sha256_and_persists_manifest() {
        let system_plain = b"cosmodroid-erofs-system-image-payload".repeat(256);
        let system_zst = zstd::stream::encode_all(system_plain.as_slice(), 3).unwrap();
        let system_hash = hex::encode(Sha256::digest(&system_plain));

        let kernel_plain = b"cosmodroid-virtio-kernel-bytes".to_vec();
        let kernel_hash = hex::encode(Sha256::digest(&kernel_plain));

        let base_url = spawn_mock_http_server(vec![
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
                    sha256: system_hash,
                    compressed_bytes: system_zst.len() as u64,
                    uncompressed_bytes: system_plain.len() as u64,
                },
                ImageArtifact {
                    role: ArtifactRole::BootKernel,
                    filename: "vmlinuz".into(),
                    download_url: format!("{base_url}/vmlinuz"),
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

        let _ = tokio::fs::remove_dir_all(&root).await;
    }
}
