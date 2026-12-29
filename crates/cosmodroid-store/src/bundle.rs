//! Local `.apk`, `.xapk`, `.apkm`, and `.apks` bundle unpacker with zip-slip protection.
//!
//! Splits bundled archives into an ordered list of base/split `.apk` files and optional
//! `.obb` expansion files ready for `pm install-create` inside the Android guest.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zip::ZipArchive;

use crate::StoreError;

/// Result of unpacking a local Android package or multi-split archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnpackedBundle {
    /// Detected package name from `manifest.json` / `info.json` if present.
    pub package_name: Option<String>,
    /// Detected human-readable title if present in bundle metadata.
    pub title: Option<String>,
    /// Extracted `.apk` files with the base APK ordered first.
    pub apk_paths: Vec<PathBuf>,
    /// Extracted `.obb` expansion files (if any).
    pub obb_paths: Vec<PathBuf>,
}

/// Returns `true` if `path` has a multi-split bundle extension (`.xapk`, `.apkm`, `.apks`).
pub fn is_bundle_archive(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "xapk" | "apkm" | "apks"))
}

/// Unpacks a `.xapk`, `.apkm`, or `.apks` archive into `dest_dir`, or returns a plain `.apk`
/// directly without copying.
///
/// Enforces zip-slip traversal protection by rejecting any archive entry whose path escapes
/// `dest_dir`.
pub fn unpack_package_bundle(
    bundle_path: &Path,
    dest_dir: &Path,
) -> Result<UnpackedBundle, StoreError> {
    if !bundle_path.is_file() {
        return Err(StoreError::NotFound(format!(
            "package file not found: {}",
            bundle_path.display()
        )));
    }

    if !is_bundle_archive(bundle_path) {
        return Ok(UnpackedBundle {
            package_name: None,
            title: None,
            apk_paths: vec![bundle_path.to_path_buf()],
            obb_paths: Vec::new(),
        });
    }

    fs::create_dir_all(dest_dir).map_err(|err| {
        StoreError::Io(format!(
            "failed creating unpack directory {}: {err}",
            dest_dir.display()
        ))
    })?;

    let file = File::open(bundle_path).map_err(|err| {
        StoreError::Io(format!(
            "failed opening bundle {}: {err}",
            bundle_path.display()
        ))
    })?;
    let mut archive = ZipArchive::new(file)
        .map_err(|err| StoreError::InvalidBundle(format!("invalid zip bundle: {err}")))?;

    let mut package_name = None;
    let mut title = None;
    let mut apk_paths = Vec::new();
    let mut obb_paths = Vec::new();

    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|err| StoreError::InvalidBundle(format!("failed reading zip entry: {err}")))?;

        let Some(rel_path) = entry.enclosed_name() else {
            let raw = entry.name().unwrap_or(std::borrow::Cow::Borrowed("?"));
            return Err(StoreError::InvalidBundle(format!(
                "unsafe path traversal detected in archive entry '{raw}'"
            )));
        };

        if entry.is_dir() {
            continue;
        }

        let file_name = rel_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();

        if file_name == "manifest.json" || file_name == "info.json" {
            let mut raw = String::new();
            io::Read::read_to_string(&mut entry, &mut raw).map_err(|err| {
                StoreError::InvalidBundle(format!("failed reading {file_name}: {err}"))
            })?;
            if let Ok(meta) = serde_json::from_str::<BundleManifestJson>(&raw) {
                package_name = meta.package_name.or(meta.pname).or(package_name);
                title = meta.name.or(meta.app_name).or(title);
            }
            continue;
        }

        let is_apk = Path::new(&file_name)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("apk"));
        let is_obb = Path::new(&file_name)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("obb"));

        if !is_apk && !is_obb {
            continue;
        }

        let safe_name = rel_path
            .file_name()
            .ok_or_else(|| StoreError::InvalidBundle("missing filename in bundle entry".into()))?;
        let out_path = dest_dir.join(safe_name);
        let mut out_file = File::create(&out_path).map_err(|err| {
            StoreError::Io(format!("failed creating {}: {err}", out_path.display()))
        })?;
        io::copy(&mut entry, &mut out_file).map_err(|err| {
            StoreError::Io(format!("failed extracting {}: {err}", out_path.display()))
        })?;

        if is_apk {
            apk_paths.push(out_path);
        } else {
            obb_paths.push(out_path);
        }
    }

    if apk_paths.is_empty() {
        return Err(StoreError::InvalidBundle(format!(
            "archive '{}' contained no .apk files",
            bundle_path.display()
        )));
    }

    sort_apks_base_first(&mut apk_paths, package_name.as_deref());

    Ok(UnpackedBundle {
        package_name,
        title,
        apk_paths,
        obb_paths,
    })
}

fn sort_apks_base_first(apks: &mut [PathBuf], package_name: Option<&str>) {
    apks.sort_by(|a, b| {
        let a_score = apk_priority_score(a, package_name);
        let b_score = apk_priority_score(b, package_name);
        a_score.cmp(&b_score).then_with(|| a.cmp(b))
    });
}

fn apk_priority_score(path: &Path, package_name: Option<&str>) -> u8 {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if name == "base.apk" || name.ends_with(".base.apk") {
        return 0;
    }
    if let Some(pkg) = package_name
        && name == format!("{}.apk", pkg.to_ascii_lowercase())
    {
        return 0;
    }
    if name.starts_with("config.") || name.contains("split_config") {
        return 2;
    }
    1
}

#[derive(Debug, Deserialize)]
struct BundleManifestJson {
    package_name: Option<String>,
    pname: Option<String>,
    name: Option<String>,
    app_name: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use uuid::Uuid;
    use zip::write::SimpleFileOptions;

    #[test]
    fn unpacks_xapk_archive_with_splits_obb_and_manifest() {
        let root = std::env::temp_dir().join(format!("cd-xapk-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let xapk_path = root.join("sample.xapk");
        let out_dir = root.join("out");

        {
            let file = File::create(&xapk_path).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let opts = SimpleFileOptions::default();

            zip.start_file("manifest.json", opts).unwrap();
            zip.write_all(
                br#"{"package_name":"com.example.game","name":"Example Game","version_code":10}"#,
            )
            .unwrap();

            zip.start_file("config.x86_64.apk", opts).unwrap();
            zip.write_all(b"fake-split-apk").unwrap();

            zip.start_file("com.example.game.apk", opts).unwrap();
            zip.write_all(b"fake-base-apk").unwrap();

            zip.start_file(
                "Android/obb/com.example.game/main.10.com.example.game.obb",
                opts,
            )
            .unwrap();
            zip.write_all(b"fake-obb-payload").unwrap();

            zip.finish().unwrap();
        }

        let unpacked = unpack_package_bundle(&xapk_path, &out_dir).unwrap();
        assert_eq!(unpacked.package_name.as_deref(), Some("com.example.game"));
        assert_eq!(unpacked.title.as_deref(), Some("Example Game"));
        assert_eq!(unpacked.apk_paths.len(), 2);
        // Base APK must be ordered before config.x86_64.apk
        assert_eq!(
            unpacked.apk_paths[0].file_name().unwrap(),
            "com.example.game.apk"
        );
        assert_eq!(
            unpacked.apk_paths[1].file_name().unwrap(),
            "config.x86_64.apk"
        );
        assert_eq!(unpacked.obb_paths.len(), 1);
        assert!(unpacked.obb_paths[0].is_file());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_zip_slip_traversal_entries() {
        let root = std::env::temp_dir().join(format!("cd-slip-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let xapk_path = root.join("evil.xapk");
        let out_dir = root.join("out");

        {
            let file = File::create(&xapk_path).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let opts = SimpleFileOptions::default();
            zip.start_file("../escape.apk", opts).unwrap();
            zip.write_all(b"malicious").unwrap();
            zip.finish().unwrap();
        }

        let err = unpack_package_bundle(&xapk_path, &out_dir).unwrap_err();
        assert!(err.to_string().contains("traversal"));

        let _ = fs::remove_dir_all(&root);
    }
}
