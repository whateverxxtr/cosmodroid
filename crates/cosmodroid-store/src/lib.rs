//! Multi-source Android application store models (`Google Play Protobuf API`, `F-Droid`,
//! and local `.apk` / `.xapk` / `.apkm` packages) and Split-APK ABI selection logic.

use async_trait::async_trait;
use cosmodroid_core::AndroidAbi;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Origin repository of a store application listing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoreSource {
    GooglePlay,
    FDroid,
    LocalPackage,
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

/// Single downloadable APK split or OBB expansion asset returned by a store provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadAsset {
    pub filename: String,
    pub url: String,
    pub size_bytes: u64,
    pub sha256: Option<String>,
    pub abi: Option<AndroidAbi>,
}

/// Errors produced by store search or download resolution.
#[derive(Debug, Error)]
pub enum StoreError {
    #[error("no compatible ABI found among available splits: {available:?}")]
    IncompatibleAbi { available: Vec<AndroidAbi> },

    #[error("authentication required for store source {0:?}")]
    AuthRequired(StoreSource),

    #[error("network/API error: {0}")]
    Transport(String),
}

/// Contract implemented by Google Play Protobuf client, F-Droid client, and local importers.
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
}
