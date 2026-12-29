//! On-demand Android `EROFS` image downloader, `zstd` decompressor, SHA-256 integrity verifier,
//! and local manifest store.

pub mod builder;
pub mod downloader;
pub mod overlay;
pub mod signing;

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use cosmodroid_core::{CosmoDroidPaths, ImageManifest};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::io::AsyncReadExt;

pub use builder::{
    ErofsReleaseInput, build_release_bundle, export_offline_bundle, import_offline_bundle,
    import_offline_bundle_verified,
};
pub use downloader::{
    CATALOG_URL_ENV, DEFAULT_CATALOG_URL, DEFAULT_IMAGE_ID, HttpImageManager, ImageCatalog,
    ImageUpdateInfo, InstalledBootFiles,
};
pub use overlay::{
    OverlayInstallSpec, OverlayManager, OverlayRecord, overlay_kind_code, parse_overlay_kind,
};
pub use signing::{
    SigningKeypairHex, generate_signing_keypair, sign_manifest_bytes, sign_manifest_file,
    signature_path_for, verify_manifest_file, verify_manifest_signature, write_keypair_files,
};

/// Errors raised while fetching, decompressing, verifying, or preparing Android OS images.
#[derive(Debug, Error)]
pub enum ImageError {
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("HTTP error while downloading image: {0}")]
    Http(String),

    #[error("failed to parse image manifest/catalog at {path}: {reason}")]
    ManifestParse { path: PathBuf, reason: String },

    #[error("failed to decompress zstd artifact {path}: {reason}")]
    Decompress { path: PathBuf, reason: String },

    #[error("SHA-256 mismatch for {filename}: expected {expected}, got {actual}")]
    ChecksumMismatch {
        filename: String,
        expected: String,
        actual: String,
    },

    #[error("image '{0}' is not installed locally")]
    ImageNotInstalled(String),

    #[error("image '{image_id}' is still referenced by VM instance(s): {instances:?}")]
    ImageInUse {
        image_id: String,
        instances: Vec<String>,
    },

    #[error("image '{image_id}' manifest is missing required artifact role {missing_role}")]
    IncompleteManifest {
        image_id: String,
        missing_role: String,
    },

    #[error("missing required image artifact: {0}")]
    MissingArtifact(PathBuf),

    #[error("overlay module '{0}' is not installed")]
    OverlayNotFound(String),

    #[error("invalid overlay module configuration: {0}")]
    InvalidOverlay(String),

    #[error("Ed25519 manifest signature verification failed: {0}")]
    SignatureInvalid(String),
}

/// Download progress notification emitted during first-launch image setup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadProgress {
    pub artifact_filename: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
}

/// Async contract for fetching remote `ImageManifest` catalogs and installing images on demand.
#[async_trait]
pub trait ImageManager: Send + Sync {
    /// Fetches available Android image manifests from configured release channels.
    async fn fetch_catalog(&self) -> Result<Vec<ImageManifest>, ImageError>;

    /// Downloads, decompresses, and SHA-256 verifies all artifacts for a manifest.
    async fn ensure_image_installed(&self, manifest: &ImageManifest)
    -> Result<PathBuf, ImageError>;
}

/// Computes the lowercase hex SHA-256 digest of a file on disk using streaming async I/O.
pub async fn compute_sha256_file(path: &Path) -> Result<String, ImageError> {
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|source| ImageError::Io {
            path: path.to_path_buf(),
            source,
        })?;

    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];

    loop {
        let read = file.read(&mut buf).await.map_err(|source| ImageError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }

    Ok(hex::encode(hasher.finalize()))
}

/// Verifies that every artifact in `manifest` is present under `paths.image_dir(&manifest.id)`
/// and matches its expected SHA-256 checksum.
pub async fn verify_installed_image(
    paths: &CosmoDroidPaths,
    manifest: &ImageManifest,
) -> Result<(), ImageError> {
    let dir = paths.image_dir(&manifest.id);

    for artifact in &manifest.artifacts {
        let file_path = dir.join(&artifact.filename);
        if !file_path.exists() {
            return Err(ImageError::MissingArtifact(file_path));
        }

        let actual = compute_sha256_file(&file_path).await?;
        let expected = artifact.sha256.to_ascii_lowercase();
        if actual != expected {
            return Err(ImageError::ChecksumMismatch {
                filename: artifact.filename.clone(),
                expected,
                actual,
            });
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use cosmodroid_core::{AndroidAbi, ArtifactRole, ImageArtifact, ImageChannel};
    use semver::Version;
    use uuid::Uuid;

    #[tokio::test]
    async fn verifies_valid_and_detects_corrupted_image_artifacts() {
        let root = std::env::temp_dir().join(format!("cosmodroid-img-test-{}", Uuid::new_v4()));
        let paths = CosmoDroidPaths::under_root(&root);
        let img_dir = paths.image_dir("aosp-test");
        tokio::fs::create_dir_all(&img_dir).await.unwrap();

        let payload = b"erofs-test-bytes";
        let file_path = img_dir.join("system.erofs");
        tokio::fs::write(&file_path, payload).await.unwrap();

        let expected_hash = compute_sha256_file(&file_path).await.unwrap();

        let mut manifest = ImageManifest {
            id: "aosp-test".into(),
            name: "Test Image".into(),
            android_api_level: 35,
            android_version: "15".into(),
            release_version: Version::new(0, 1, 0),
            channel: ImageChannel::Stable,
            primary_abi: AndroidAbi::X86_64,
            supports_16k_pages: true,
            published_at: Utc::now(),
            artifacts: vec![ImageArtifact {
                role: ArtifactRole::SystemErofs,
                filename: "system.erofs".into(),
                download_url: "https://example.invalid/system.erofs.zst".into(),
                mirror_urls: Vec::new(),
                sha256: expected_hash,
                compressed_bytes: 16,
                uncompressed_bytes: 16,
            }],
        };

        assert!(verify_installed_image(&paths, &manifest).await.is_ok());

        manifest.artifacts[0].sha256 = "f".repeat(64);
        let err = verify_installed_image(&paths, &manifest).await.unwrap_err();
        assert!(matches!(err, ImageError::ChecksumMismatch { .. }));

        let _ = tokio::fs::remove_dir_all(&root).await;
    }
}
