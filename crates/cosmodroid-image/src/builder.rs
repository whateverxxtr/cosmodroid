//! Deterministic `EROFS` release manifest builder (`manifest.json` + `catalog.json`) and
//! Offline All-in-One bundle importer.
//!
//! Powers both the automated AOSP 15/16 `x86_64` `EROFS` release pipeline (`image-builder/`)
//! and offline portable `CosmoDroid` image imports.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono::Utc;
use cosmodroid_core::{
    AndroidAbi, ArtifactRole, CosmoDroidPaths, ImageArtifact, ImageChannel, ImageManifest,
};
use semver::Version;

use crate::downloader::ImageCatalog;
use crate::{ImageError, compute_sha256_file, verify_installed_image};

/// Input parameters describing a locally built AOSP `x86_64` `EROFS` image set.
#[derive(Debug, Clone)]
pub struct ErofsReleaseInput {
    pub id: String,
    pub name: String,
    pub android_api_level: u32,
    pub android_version: String,
    pub release_version: Version,
    pub channel: ImageChannel,
    pub primary_abi: AndroidAbi,
    pub supports_16k_pages: bool,
    pub kernel_path: PathBuf,
    pub initrd_path: PathBuf,
    pub system_erofs_path: PathBuf,
    pub vendor_erofs_path: PathBuf,
    /// Base download URL prefix written into `manifest.json` (e.g. GitHub Releases URL).
    pub download_base_url: String,
    /// When `true`, compresses each artifact into `<filename>.zst` inside `output_dir`.
    pub compress_zstd: bool,
    /// `zstd` compression level (`1..=19`, recommended `3` for dev, `15..=19` for releases).
    pub zstd_level: i32,
}

/// Packages built boot/EROFS files into `output_dir`, computes uncompressed `SHA-256` digests,
/// optionally compresses with `zstd`, and writes `manifest.json` + `catalog.json`.
pub async fn build_release_bundle(
    input: &ErofsReleaseInput,
    output_dir: &Path,
) -> Result<ImageManifest, ImageError> {
    tokio::fs::create_dir_all(output_dir)
        .await
        .map_err(|source| ImageError::Io {
            path: output_dir.to_path_buf(),
            source,
        })?;

    let specs = [
        (ArtifactRole::BootKernel, "vmlinuz", &input.kernel_path),
        (ArtifactRole::Initrd, "initrd.img", &input.initrd_path),
        (
            ArtifactRole::SystemErofs,
            "system.erofs",
            &input.system_erofs_path,
        ),
        (
            ArtifactRole::VendorErofs,
            "vendor.erofs",
            &input.vendor_erofs_path,
        ),
    ];

    let base_url = input.download_base_url.trim_end_matches('/');
    let mut artifacts = Vec::with_capacity(specs.len());

    for (role, filename, src_path) in specs {
        if !src_path.is_file() {
            return Err(ImageError::MissingArtifact(src_path.clone()));
        }

        let sha256 = compute_sha256_file(src_path).await?;
        let uncompressed_bytes = tokio::fs::metadata(src_path)
            .await
            .map_err(|source| ImageError::Io {
                path: src_path.clone(),
                source,
            })?
            .len();

        let (remote_name, compressed_bytes) = if input.compress_zstd {
            let zst_name = format!("{filename}.zst");
            let dst = output_dir.join(&zst_name);
            let src_owned = src_path.clone();
            let dst_owned = dst.clone();
            let level = input.zstd_level.clamp(1, 19);
            let size = tokio::task::spawn_blocking(move || {
                compress_file_zstd(&src_owned, &dst_owned, level)
            })
            .await
            .map_err(|err| ImageError::Decompress {
                path: dst.clone(),
                reason: err.to_string(),
            })??;
            (zst_name, size)
        } else {
            let dst = output_dir.join(filename);
            if dst != *src_path {
                tokio::fs::copy(src_path, &dst)
                    .await
                    .map_err(|source| ImageError::Io { path: dst, source })?;
            }
            (filename.to_string(), uncompressed_bytes)
        };

        let download_url = if base_url.is_empty() {
            remote_name
        } else {
            format!("{base_url}/{remote_name}")
        };

        artifacts.push(ImageArtifact {
            role,
            filename: filename.to_string(),
            download_url,
            mirror_urls: Vec::new(),
            sha256,
            compressed_bytes,
            uncompressed_bytes,
        });
    }

    let manifest = ImageManifest {
        id: input.id.clone(),
        name: input.name.clone(),
        android_api_level: input.android_api_level,
        android_version: input.android_version.clone(),
        release_version: input.release_version.clone(),
        channel: input.channel,
        primary_abi: input.primary_abi,
        supports_16k_pages: input.supports_16k_pages,
        published_at: Utc::now(),
        artifacts,
    };

    write_json_atomic(&output_dir.join("manifest.json"), &manifest)?;
    let catalog = ImageCatalog {
        schema_version: 1,
        images: vec![manifest.clone()],
    };
    write_json_atomic(&output_dir.join("catalog.json"), &catalog)?;

    Ok(manifest)
}

/// Imports an **Offline All-in-One `EROFS` Bundle** directory (`manifest.json` + either raw or
/// `.zst` artifacts) OR a single bootable `x86_64` Android `.iso` image file into
/// `paths.image_dir(&manifest.id)` and verifies `SHA-256` integrity.
pub async fn import_offline_bundle(
    paths: &CosmoDroidPaths,
    bundle_dir: &Path,
) -> Result<ImageManifest, ImageError> {
    import_offline_bundle_verified(paths, bundle_dir, None).await
}

/// Imports an **Offline All-in-One `EROFS` Bundle** directory (optionally verifying its detached
/// `Ed25519` signature `manifest.json.sig`) OR a single bootable `x86_64` Android `.iso` file.
pub async fn import_offline_bundle_verified(
    paths: &CosmoDroidPaths,
    bundle_dir: &Path,
    public_key_or_path: Option<&str>,
) -> Result<ImageManifest, ImageError> {
    if bundle_dir.is_file()
        && bundle_dir
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("iso"))
    {
        if public_key_or_path.is_some() {
            return Err(ImageError::SignatureInvalid(
                "detached Ed25519 signatures require a bundle directory containing manifest.json.sig"
                    .into(),
            ));
        }
        return import_single_iso_image(paths, bundle_dir).await;
    }

    let manifest_path = bundle_dir.join("manifest.json");
    if !manifest_path.is_file() {
        return Err(ImageError::MissingArtifact(manifest_path));
    }

    if let Some(pub_key) = public_key_or_path {
        crate::signing::verify_manifest_file(&manifest_path, pub_key)?;
    }

    let raw = tokio::fs::read_to_string(&manifest_path)
        .await
        .map_err(|source| ImageError::Io {
            path: manifest_path.clone(),
            source,
        })?;
    let manifest: ImageManifest =
        serde_json::from_str(&raw).map_err(|err| ImageError::ManifestParse {
            path: manifest_path.clone(),
            reason: err.to_string(),
        })?;

    let target_dir = paths.image_dir(&manifest.id);
    tokio::fs::create_dir_all(&target_dir)
        .await
        .map_err(|source| ImageError::Io {
            path: target_dir.clone(),
            source,
        })?;

    for artifact in &manifest.artifacts {
        let raw_candidate = bundle_dir.join(&artifact.filename);
        let zst_candidate = bundle_dir.join(format!("{}.zst", artifact.filename));
        let dst = target_dir.join(&artifact.filename);

        if raw_candidate.is_file() {
            tokio::fs::copy(&raw_candidate, &dst)
                .await
                .map_err(|source| ImageError::Io { path: dst, source })?;
        } else if zst_candidate.is_file() {
            let src = zst_candidate.clone();
            let dst_clone = dst.clone();
            tokio::task::spawn_blocking(move || decompress_file_zstd(&src, &dst_clone))
                .await
                .map_err(|err| ImageError::Decompress {
                    path: zst_candidate,
                    reason: err.to_string(),
                })??;
        } else {
            return Err(ImageError::MissingArtifact(raw_candidate));
        }
    }

    verify_installed_image(paths, &manifest).await?;

    // Preserve exact manifest bytes so any detached Ed25519 signature remains valid after import.
    let target_manifest = target_dir.join("manifest.json");
    tokio::fs::copy(&manifest_path, &target_manifest)
        .await
        .map_err(|source| ImageError::Io {
            path: target_manifest,
            source,
        })?;

    let src_sig = crate::signing::signature_path_for(&manifest_path);
    if src_sig.is_file() {
        let dst_sig = crate::signing::signature_path_for(&target_dir.join("manifest.json"));
        tokio::fs::copy(&src_sig, &dst_sig)
            .await
            .map_err(|source| ImageError::Io {
                path: dst_sig,
                source,
            })?;
    }

    Ok(manifest)
}

/// Exports a locally installed Android `EROFS` image into a self-contained portable offline bundle
/// directory (`manifest.json`, `catalog.json`, optional `manifest.json.sig`, and raw or `.zst`
/// artifacts) suitable for USB drives or air-gapped Linux machines.
pub async fn export_offline_bundle(
    paths: &CosmoDroidPaths,
    image_id: &str,
    out_dir: &Path,
    compress_zstd: bool,
    zstd_level: i32,
) -> Result<ImageManifest, ImageError> {
    let src_dir = paths.image_dir(image_id);
    let src_manifest = src_dir.join("manifest.json");
    if !src_manifest.is_file() {
        return Err(ImageError::ImageNotInstalled(image_id.to_string()));
    }

    let raw = tokio::fs::read_to_string(&src_manifest)
        .await
        .map_err(|source| ImageError::Io {
            path: src_manifest.clone(),
            source,
        })?;
    let manifest: ImageManifest =
        serde_json::from_str(&raw).map_err(|err| ImageError::ManifestParse {
            path: src_manifest.clone(),
            reason: err.to_string(),
        })?;

    verify_installed_image(paths, &manifest).await?;

    tokio::fs::create_dir_all(out_dir)
        .await
        .map_err(|source| ImageError::Io {
            path: out_dir.to_path_buf(),
            source,
        })?;

    let level = zstd_level.clamp(1, 19);
    for artifact in &manifest.artifacts {
        let src_file = src_dir.join(&artifact.filename);
        if compress_zstd {
            let dst_file = out_dir.join(format!("{}.zst", artifact.filename));
            let src_owned = src_file.clone();
            let dst_owned = dst_file.clone();
            tokio::task::spawn_blocking(move || compress_file_zstd(&src_owned, &dst_owned, level))
                .await
                .map_err(|err| ImageError::Decompress {
                    path: dst_file,
                    reason: err.to_string(),
                })??;
        } else {
            let dst_file = out_dir.join(&artifact.filename);
            tokio::fs::copy(&src_file, &dst_file)
                .await
                .map_err(|source| ImageError::Io {
                    path: dst_file,
                    source,
                })?;
        }
    }

    // Copy original manifest bytes verbatim to preserve any detached signature.
    let out_manifest = out_dir.join("manifest.json");
    tokio::fs::copy(&src_manifest, &out_manifest)
        .await
        .map_err(|source| ImageError::Io {
            path: out_manifest,
            source,
        })?;

    let src_sig = crate::signing::signature_path_for(&src_manifest);
    if src_sig.is_file() {
        let out_sig = crate::signing::signature_path_for(&out_dir.join("manifest.json"));
        tokio::fs::copy(&src_sig, &out_sig)
            .await
            .map_err(|source| ImageError::Io {
                path: out_sig,
                source,
            })?;
    }

    let catalog = ImageCatalog {
        schema_version: 1,
        images: vec![manifest.clone()],
    };
    write_json_atomic(&out_dir.join("catalog.json"), &catalog)?;

    Ok(manifest)
}

fn compress_file_zstd(src: &Path, dst: &Path, level: i32) -> Result<u64, ImageError> {
    let mut input = fs::File::open(src).map_err(|source| ImageError::Io {
        path: src.to_path_buf(),
        source,
    })?;
    let output = fs::File::create(dst).map_err(|source| ImageError::Io {
        path: dst.to_path_buf(),
        source,
    })?;
    let mut encoder =
        zstd::stream::write::Encoder::new(output, level).map_err(|err| ImageError::Decompress {
            path: dst.to_path_buf(),
            reason: err.to_string(),
        })?;
    io::copy(&mut input, &mut encoder).map_err(|err| ImageError::Decompress {
        path: dst.to_path_buf(),
        reason: err.to_string(),
    })?;
    encoder.finish().map_err(|err| ImageError::Decompress {
        path: dst.to_path_buf(),
        reason: err.to_string(),
    })?;
    let len = fs::metadata(dst)
        .map_err(|source| ImageError::Io {
            path: dst.to_path_buf(),
            source,
        })?
        .len();
    Ok(len)
}

fn decompress_file_zstd(src: &Path, dst: &Path) -> Result<(), ImageError> {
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

async fn import_single_iso_image(
    paths: &CosmoDroidPaths,
    iso_path: &Path,
) -> Result<ImageManifest, ImageError> {
    let filename = iso_path
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ImageError::MissingArtifact(iso_path.to_path_buf()))?
        .to_string();
    let stem = iso_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("android-iso");
    let slug = sanitize_image_slug(stem);

    let target_dir = paths.image_dir(&slug);
    tokio::fs::create_dir_all(&target_dir)
        .await
        .map_err(|source| ImageError::Io {
            path: target_dir.clone(),
            source,
        })?;

    let dst_iso = target_dir.join(&filename);
    if dst_iso != iso_path {
        tokio::fs::copy(iso_path, &dst_iso)
            .await
            .map_err(|source| ImageError::Io {
                path: dst_iso.clone(),
                source,
            })?;
    }

    let size_bytes = tokio::fs::metadata(&dst_iso)
        .await
        .map_err(|source| ImageError::Io {
            path: dst_iso.clone(),
            source,
        })?
        .len();
    let sha256 = compute_sha256_file(&dst_iso).await?;

    let manifest = ImageManifest {
        id: slug,
        name: format!("Local Android ISO ({stem})"),
        android_api_level: 33,
        android_version: "13".into(),
        release_version: Version::new(1, 0, 0),
        channel: ImageChannel::Stable,
        primary_abi: AndroidAbi::X86_64,
        supports_16k_pages: false,
        published_at: Utc::now(),
        artifacts: vec![ImageArtifact {
            role: ArtifactRole::BootIso,
            filename,
            download_url: format!("file://{}", dst_iso.display()),
            mirror_urls: Vec::new(),
            sha256,
            compressed_bytes: size_bytes,
            uncompressed_bytes: size_bytes,
        }],
    };

    write_json_atomic(&target_dir.join("manifest.json"), &manifest)?;
    Ok(manifest)
}

fn sanitize_image_slug(raw: &str) -> String {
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
        "local-android-iso".into()
    } else {
        trimmed
    }
}

fn write_json_atomic<T: serde::Serialize>(path: &Path, value: &T) -> Result<(), ImageError> {
    let body = serde_json::to_vec_pretty(value).map_err(|err| ImageError::ManifestParse {
        path: path.to_path_buf(),
        reason: err.to_string(),
    })?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, body).map_err(|source| ImageError::Io {
        path: tmp.clone(),
        source,
    })?;
    fs::rename(&tmp, path).map_err(|source| ImageError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HttpImageManager;
    use uuid::Uuid;

    #[tokio::test]
    async fn builds_zstd_release_bundle_and_imports_offline_with_sha256_check() {
        let root = std::env::temp_dir().join(format!("cd-bld-{}", Uuid::new_v4()));
        let raw_dir = root.join("raw");
        let dist_dir = root.join("dist");
        tokio::fs::create_dir_all(&raw_dir).await.unwrap();

        let kernel = raw_dir.join("vmlinuz");
        let initrd = raw_dir.join("initrd.img");
        let system = raw_dir.join("system.erofs");
        let vendor = raw_dir.join("vendor.erofs");
        tokio::fs::write(&kernel, b"fake-linux-6.12-virtio-kernel")
            .await
            .unwrap();
        tokio::fs::write(&initrd, b"fake-initrd-erofs-mounter")
            .await
            .unwrap();
        tokio::fs::write(&system, vec![0x42u8; 4096]).await.unwrap();
        tokio::fs::write(&vendor, vec![0x24u8; 2048]).await.unwrap();

        let manifest = build_release_bundle(
            &ErofsReleaseInput {
                id: "aosp-15-x86_64".into(),
                name: "CosmoDroid AOSP 15 x86_64 VirtIO".into(),
                android_api_level: 35,
                android_version: "15".into(),
                release_version: Version::new(0, 5, 0),
                channel: ImageChannel::Stable,
                primary_abi: AndroidAbi::X86_64,
                supports_16k_pages: true,
                kernel_path: kernel,
                initrd_path: initrd,
                system_erofs_path: system,
                vendor_erofs_path: vendor,
                download_base_url: "https://example.invalid/releases/v0.5.0".into(),
                compress_zstd: true,
                zstd_level: 3,
            },
            &dist_dir,
        )
        .await
        .unwrap();

        assert_eq!(manifest.artifacts.len(), 4);
        assert!(dist_dir.join("manifest.json").is_file());
        assert!(dist_dir.join("catalog.json").is_file());
        assert!(dist_dir.join("system.erofs.zst").is_file());

        // Import as an Offline All-in-One bundle and confirm boot files resolve cleanly
        let paths = CosmoDroidPaths::under_root(root.join("installed"));
        paths.ensure_all().unwrap();
        let imported = import_offline_bundle(&paths, &dist_dir).await.unwrap();
        assert_eq!(imported.id, "aosp-15-x86_64");

        let mgr = HttpImageManager::new(paths).unwrap();
        let boot = mgr.resolve_boot_files("aosp-15-x86_64").unwrap();
        assert!(boot.boot_iso_path.is_none());
        assert!(boot.system_erofs_path.is_file());
        assert!(boot.vendor_erofs_path.is_file());

        let _ = tokio::fs::remove_dir_all(&root).await;
    }

    #[tokio::test]
    async fn imports_single_bootable_iso_file_and_resolves_boot_files() {
        let root = std::env::temp_dir().join(format!("cd-iso-{}", Uuid::new_v4()));
        tokio::fs::create_dir_all(&root).await.unwrap();
        let src_iso = root.join("Bliss-v16.9.7-FOSS.iso");
        tokio::fs::write(&src_iso, b"fake-bootable-android-iso-bytes")
            .await
            .unwrap();

        let paths = CosmoDroidPaths::under_root(root.join("installed"));
        paths.ensure_all().unwrap();
        let imported = import_offline_bundle(&paths, &src_iso).await.unwrap();
        assert_eq!(imported.id, "bliss-v16-9-7-foss");
        assert_eq!(imported.artifacts.len(), 1);
        assert_eq!(imported.artifacts[0].role, ArtifactRole::BootIso);

        let mgr = HttpImageManager::new(paths.clone()).unwrap();
        let boot = mgr.resolve_boot_files(&imported.id).unwrap();
        assert!(boot.boot_iso_path.as_deref().is_some_and(Path::is_file));
        verify_installed_image(&paths, &imported).await.unwrap();

        let _ = tokio::fs::remove_dir_all(&root).await;
    }

    #[tokio::test]
    async fn exports_and_reimports_signed_offline_bundle() {
        let root = std::env::temp_dir().join(format!("cd-exp-{}", Uuid::new_v4()));
        let raw_dir = root.join("raw");
        let dist_dir = root.join("dist");
        let export_dir = root.join("usb-export");
        tokio::fs::create_dir_all(&raw_dir).await.unwrap();

        for (name, data) in [
            ("vmlinuz", b"kernel".as_slice()),
            ("initrd.img", b"initrd".as_slice()),
            ("system.erofs", b"system-erofs-data".as_slice()),
            ("vendor.erofs", b"vendor-erofs-data".as_slice()),
        ] {
            tokio::fs::write(raw_dir.join(name), data).await.unwrap();
        }

        build_release_bundle(
            &ErofsReleaseInput {
                id: "aosp-15-signed".into(),
                name: "Signed AOSP 15".into(),
                android_api_level: 35,
                android_version: "15".into(),
                release_version: Version::new(0, 5, 0),
                channel: ImageChannel::Stable,
                primary_abi: AndroidAbi::X86_64,
                supports_16k_pages: true,
                kernel_path: raw_dir.join("vmlinuz"),
                initrd_path: raw_dir.join("initrd.img"),
                system_erofs_path: raw_dir.join("system.erofs"),
                vendor_erofs_path: raw_dir.join("vendor.erofs"),
                download_base_url: "https://example.invalid/v0.5.0".into(),
                compress_zstd: false,
                zstd_level: 3,
            },
            &dist_dir,
        )
        .await
        .unwrap();

        let pair = crate::signing::generate_signing_keypair();
        let (priv_path, pub_path) =
            crate::signing::write_keypair_files(&root.join("keys"), &pair).unwrap();
        crate::signing::sign_manifest_file(&dist_dir.join("manifest.json"), &priv_path).unwrap();

        let paths_a = CosmoDroidPaths::under_root(root.join("machine-a"));
        paths_a.ensure_all().unwrap();
        import_offline_bundle_verified(&paths_a, &dist_dir, Some(&pub_path.to_string_lossy()))
            .await
            .unwrap();

        export_offline_bundle(&paths_a, "aosp-15-signed", &export_dir, true, 3)
            .await
            .unwrap();
        assert!(export_dir.join("manifest.json.sig").is_file());
        assert!(export_dir.join("system.erofs.zst").is_file());

        let paths_b = CosmoDroidPaths::under_root(root.join("machine-b"));
        paths_b.ensure_all().unwrap();
        import_offline_bundle_verified(&paths_b, &export_dir, Some(&pair.public_key_hex))
            .await
            .unwrap();

        let _ = tokio::fs::remove_dir_all(&root).await;
    }
}
