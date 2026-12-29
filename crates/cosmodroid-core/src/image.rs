//! Android image manifest, ABI definitions, and modular overlay types.

use chrono::{DateTime, Utc};
use semver::Version;
use serde::{Deserialize, Serialize};

/// Supported Android native binary ABIs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AndroidAbi {
    /// Native 64-bit x86 (`x86_64`) — preferred for maximum speed with zero translation.
    X86_64,
    /// 64-bit ARM (`arm64-v8a`) — executed via optional translation layer on `x86_64` hosts.
    Arm64V8a,
    /// Legacy 32-bit ARM (`armeabi-v7a`).
    ArmeabiV7a,
    /// Legacy 32-bit x86 (`x86`).
    X86,
}

impl AndroidAbi {
    /// Returns the standard Android `ro.product.cpu.abi` identifier.
    pub const fn as_android_str(self) -> &'static str {
        match self {
            Self::X86_64 => "x86_64",
            Self::Arm64V8a => "arm64-v8a",
            Self::ArmeabiV7a => "armeabi-v7a",
            Self::X86 => "x86",
        }
    }
}

/// Release channel for downloadable Android system images.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImageChannel {
    Stable,
    Beta,
    Nightly,
}

impl ImageChannel {
    /// Returns the canonical lowercase channel slug (`stable`, `beta`, or `nightly`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Beta => "beta",
            Self::Nightly => "nightly",
        }
    }

    /// Parses a channel name case-insensitively.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "stable" => Some(Self::Stable),
            "beta" => Some(Self::Beta),
            "nightly" => Some(Self::Nightly),
            _ => None,
        }
    }
}

/// Functional role of each file in a downloadable Android image bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactRole {
    /// Read-only Android `system.erofs` partition image.
    SystemErofs,
    /// Read-only Android `vendor.erofs` partition image.
    VendorErofs,
    /// Direct-boot Linux kernel image (`bzImage` / `vmlinuz`) tailored for `VirtIO`.
    BootKernel,
    /// Initial ramdisk (`initrd.img`) mounting EROFS partitions and overlay userdata.
    Initrd,
    /// Bootable `x86_64` Android Live/Installer `.iso` image (e.g. Bliss OS FOSS).
    BootIso,
}

/// Single verifiable file inside an Android image release bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageArtifact {
    pub role: ArtifactRole,
    pub filename: String,
    pub download_url: String,
    /// Optional fallback mirror URLs tried automatically if `download_url` fails or resets.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mirror_urls: Vec<String>,
    /// Lowercase hex SHA-256 digest of the uncompressed artifact.
    pub sha256: String,
    /// Compressed transfer size in bytes (e.g. `.zst`).
    pub compressed_bytes: u64,
    /// Uncompressed on-disk size in bytes.
    pub uncompressed_bytes: u64,
}

impl ImageArtifact {
    /// Returns the primary `download_url` followed by any configured `mirror_urls`.
    pub fn candidate_urls(&self) -> Vec<&str> {
        let mut urls = Vec::with_capacity(1 + self.mirror_urls.len());
        urls.push(self.download_url.as_str());
        for m in &self.mirror_urls {
            if !m.trim().is_empty() {
                urls.push(m.as_str());
            }
        }
        urls
    }
}

/// Manifest describing an on-demand downloadable Android system image.
///
/// Instead of embedding a multi-gigabyte installer `.iso`, `CosmoDroid` fetches
/// pre-built, read-only `EROFS` partitions on first launch and pairs them with
/// per-instance Copy-on-Write `userdata` disks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageManifest {
    /// Unique image identifier (e.g. `aosp-15-x86_64-2026.12`).
    pub id: String,
    /// Human-readable display name.
    pub name: String,
    /// Android API level (e.g. `35` for Android 15, `36` for Android 16).
    pub android_api_level: u32,
    /// Human-readable Android version (e.g. `"15"`).
    pub android_version: String,
    /// Release version of this `CosmoDroid` image build.
    pub release_version: Version,
    pub channel: ImageChannel,
    pub primary_abi: AndroidAbi,
    /// Whether the guest kernel and runtime support 16 KB memory pages.
    pub supports_16k_pages: bool,
    pub published_at: DateTime<Utc>,
    pub artifacts: Vec<ImageArtifact>,
}

impl ImageManifest {
    /// Total compressed download size in bytes across all artifacts.
    pub fn total_download_bytes(&self) -> u64 {
        self.artifacts.iter().map(|a| a.compressed_bytes).sum()
    }

    /// Total uncompressed storage size in bytes across all artifacts.
    pub fn total_disk_bytes(&self) -> u64 {
        self.artifacts.iter().map(|a| a.uncompressed_bytes).sum()
    }
}

/// Categories of optional, modular overlay layers mounted without mutating the base OS image.
///
/// Keeping third-party or proprietary runtimes strictly outside the base GPL-3.0 image
/// maintains clean open-source licensing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayModuleKind {
    /// Open-source `microG` GMS re-implementation (bundled/default open-source layer).
    MicroG,
    /// User-installed ARM binary translation module (e.g. `libndk_translation` or `libhoudini`).
    ArmTranslator,
    /// User-installed Google Mobile Services package.
    GoogleServices,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_totals_sum_all_artifacts() {
        let manifest = ImageManifest {
            id: "aosp-15-x86_64-test".into(),
            name: "AOSP 15 VirtIO".into(),
            android_api_level: 35,
            android_version: "15".into(),
            release_version: Version::new(0, 1, 0),
            channel: ImageChannel::Beta,
            primary_abi: AndroidAbi::X86_64,
            supports_16k_pages: true,
            published_at: Utc::now(),
            artifacts: vec![
                ImageArtifact {
                    role: ArtifactRole::SystemErofs,
                    filename: "system.erofs".into(),
                    download_url: "https://example.invalid/system.erofs.zst".into(),
                    mirror_urls: Vec::new(),
                    sha256: "0".repeat(64),
                    compressed_bytes: 600_000_000,
                    uncompressed_bytes: 1_200_000_000,
                },
                ImageArtifact {
                    role: ArtifactRole::BootKernel,
                    filename: "vmlinuz".into(),
                    download_url: "https://example.invalid/vmlinuz.zst".into(),
                    mirror_urls: Vec::new(),
                    sha256: "1".repeat(64),
                    compressed_bytes: 12_000_000,
                    uncompressed_bytes: 18_000_000,
                },
            ],
        };

        assert_eq!(manifest.total_download_bytes(), 612_000_000);
        assert_eq!(manifest.total_disk_bytes(), 1_218_000_000);
    }
}
