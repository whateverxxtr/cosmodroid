//! Multi-source Android application store engine (`Google Play` storefront + `FDFE` `Protobuf`
//! delivery, `F-Droid` JSON API, and local `.apk` / `.xapk` / `.apkm` / `.apks` bundle unpacker)
//! plus Split-APK ABI selection and compatibility badges.

pub mod aggregator;
pub mod auth;
pub mod bundle;
pub mod compat;
pub mod fdroid;
pub mod google_play;
pub mod icon_cache;
pub mod protobuf_wire;

use async_trait::async_trait;
use cosmodroid_core::AndroidAbi;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use aggregator::{AssetDownloadProgress, AvailableAppUpdate, StoreAggregator};
pub use auth::PlayAuthStore;
pub use bundle::{UnpackedBundle, is_bundle_archive, unpack_package_bundle};
pub use compat::{
    CompatibilityDatabase, CompatibilityEntry, compatibility_badge_code, lookup_compatibility,
};
pub use fdroid::{FDroidConfig, FDroidProvider};
pub use google_play::{GooglePlayConfig, GooglePlayProvider, PlayAuthSession};
pub use icon_cache::{IconCache, MAX_ICON_BYTES};
pub use protobuf_wire::{
    ExpansionFileEntry, ParsedDeliveryData, SplitDeliveryEntry, decode_delivery_response,
    encode_delivery_response_wrapper,
};

/// Origin repository of a store application listing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoreSource {
    GooglePlay,
    FDroid,
    LocalPackage,
}

impl StoreSource {
    /// Returns the canonical `snake_case` IPC identifier for this store source.
    pub const fn as_code(self) -> &'static str {
        match self {
            Self::GooglePlay => "google_play",
            Self::FDroid => "f_droid",
            Self::LocalPackage => "local_package",
        }
    }

    /// Parses a user/IPC store source string (`"google_play"`, `"f_droid"`, `"fdroid"`, `"auto"`).
    pub fn from_source_hint(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "google_play" | "play" | "googleplay" => Some(Self::GooglePlay),
            "f_droid" | "fdroid" => Some(Self::FDroid),
            "local" | "local_package" => Some(Self::LocalPackage),
            _ => None,
        }
    }
}

/// Community/database compatibility rating shown on every store page so users know upfront
/// whether anti-cheat or Play Integrity blocks a title.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompatibilityBadge {
    Verified,
    Playable,
    RequiresArmTranslator,
    BlockedByAntiCheat,
    Unknown,
}

/// Rich metadata displayed inside the COSMIC native Store UI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoreAppDetails {
    pub package_name: String,
    pub title: String,
    pub developer: String,
    pub summary: String,
    pub description: String,
    pub version_name: String,
    pub version_code: i64,
    pub rating: Option<f32>,
    pub icon_url: Option<String>,
    pub screenshot_urls: Vec<String>,
    pub download_size_bytes: Option<u64>,
    pub available_abis: Vec<AndroidAbi>,
    pub source: StoreSource,
    pub compatibility: CompatibilityBadge,
}

/// Single downloadable APK split or `OBB` expansion asset returned by a store provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadAsset {
    pub filename: String,
    pub url: String,
    pub size_bytes: u64,
    pub sha256: Option<String>,
    pub abi: Option<AndroidAbi>,
}

/// Errors produced by store search, protocol decoding, bundle unpacking, or downloads.
#[derive(Debug, Error)]
pub enum StoreError {
    #[error("no compatible ABI found among available splits: {available:?}")]
    IncompatibleAbi { available: Vec<AndroidAbi> },

    #[error("authentication required for store source {0:?}")]
    AuthRequired(StoreSource),

    #[error("application not found: {0}")]
    NotFound(String),

    #[error("network/API error: {0}")]
    Transport(String),

    #[error("protocol or metadata parsing error: {0}")]
    Protocol(String),

    #[error("invalid package bundle: {0}")]
    InvalidBundle(String),

    #[error("SHA-256 mismatch for {filename}: expected {expected}, got {actual}")]
    ChecksumMismatch {
        filename: String,
        expected: String,
        actual: String,
    },

    #[error("filesystem I/O error: {0}")]
    Io(String),
}

/// Contract implemented by Google Play `Protobuf` client, F-Droid client, and local importers.
#[async_trait]
pub trait AppStoreProvider: Send + Sync {
    fn source(&self) -> StoreSource;

    async fn search(&self, query: &str, limit: usize) -> Result<Vec<StoreAppDetails>, StoreError>;

    async fn details(&self, package_name: &str) -> Result<StoreAppDetails, StoreError>;

    async fn resolve_download(
        &self,
        package_name: &str,
        preferred_abi: AndroidAbi,
    ) -> Result<Vec<DownloadAsset>, StoreError>;
}

/// Selects the optimal native ABI from a package's available split APKs.
///
/// Preference order on an `x86_64` host:
/// 1. `x86_64` (native, zero translation overhead)
/// 2. `arm64-v8a` (if an optional ARM64 translation overlay is active)
/// 3. `x86` (native 32-bit)
/// 4. `armeabi-v7a` (if ARM translation is active)
pub fn select_best_abi(
    available: &[AndroidAbi],
    arm_translator_enabled: bool,
) -> Result<AndroidAbi, StoreError> {
    let priority: &[AndroidAbi] = if arm_translator_enabled {
        &[
            AndroidAbi::X86_64,
            AndroidAbi::Arm64V8a,
            AndroidAbi::X86,
            AndroidAbi::ArmeabiV7a,
        ]
    } else {
        &[AndroidAbi::X86_64, AndroidAbi::X86]
    };

    priority
        .iter()
        .copied()
        .find(|candidate| available.contains(candidate))
        .ok_or_else(|| StoreError::IncompatibleAbi {
            available: available.to_vec(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_native_x86_64_even_when_arm_translator_is_enabled() {
        let abis = vec![AndroidAbi::Arm64V8a, AndroidAbi::X86_64];
        assert_eq!(select_best_abi(&abis, true).unwrap(), AndroidAbi::X86_64);
    }

    #[test]
    fn falls_back_to_arm64_only_when_translator_enabled() {
        let abis = vec![AndroidAbi::Arm64V8a, AndroidAbi::ArmeabiV7a];
        assert_eq!(select_best_abi(&abis, true).unwrap(), AndroidAbi::Arm64V8a);
        assert!(select_best_abi(&abis, false).is_err());
    }

    #[test]
    fn parses_store_source_hints() {
        assert_eq!(
            StoreSource::from_source_hint("google_play"),
            Some(StoreSource::GooglePlay)
        );
        assert_eq!(
            StoreSource::from_source_hint("fdroid"),
            Some(StoreSource::FDroid)
        );
        assert_eq!(StoreSource::from_source_hint("auto"), None);
    }
}
