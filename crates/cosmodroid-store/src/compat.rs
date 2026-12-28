//! Extensible open-source Android app compatibility database for `CosmoDroid`.
//!
//! Combines a curated built-in compatibility table with an optional user/community
//! `~/.config/cosmodroid/compatibility.json` overlay so players see anti-cheat,
//! Play Integrity, ARM-translator, and GPU recommendations upfront.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{CompatibilityBadge, StoreError};

/// Detailed compatibility metadata for a single Android package ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompatibilityEntry {
    pub badge: CompatibilityBadge,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub recommended_gpu: Option<String>,
}

/// Extensible lookup table combining built-in entries with optional `compatibility.json` overrides.
#[derive(Debug, Clone, Default)]
pub struct CompatibilityDatabase {
    overrides: BTreeMap<String, CompatibilityEntry>,
}

impl CompatibilityDatabase {
    /// Creates a database using only the curated built-in compatibility list.
    pub fn built_in() -> Self {
        Self::default()
    }

    /// Loads optional overrides from `<config_dir>/compatibility.json`, falling back cleanly
    /// to the built-in table if the file does not exist.
    pub fn load_from_config_dir(config_dir: &Path) -> Self {
        let path = config_dir.join("compatibility.json");
        if !path.is_file() {
            return Self::built_in();
        }
        Self::load_from_file(&path).unwrap_or_else(|_| Self::built_in())
    }

    /// Parses a JSON file mapping package names (or a `{"entries": {...}}` envelope) to
    /// [`CompatibilityEntry`] records.
    pub fn load_from_file(path: &Path) -> Result<Self, StoreError> {
        let raw = fs::read_to_string(path)
            .map_err(|err| StoreError::Io(format!("failed reading {}: {err}", path.display())))?;
        Self::from_json_str(&raw)
    }

    /// Parses overrides from a JSON string.
    pub fn from_json_str(raw: &str) -> Result<Self, StoreError> {
        if let Ok(wrapped) = serde_json::from_str::<CompatibilityFileEnvelope>(raw)
            && !wrapped.entries.is_empty()
        {
            return Ok(Self {
                overrides: wrapped.entries,
            });
        }
        let map = serde_json::from_str::<BTreeMap<String, CompatibilityEntry>>(raw)
            .map_err(|err| StoreError::Protocol(format!("invalid compatibility.json: {err}")))?;
        Ok(Self { overrides: map })
    }

    /// Resolves the [`CompatibilityEntry`] for `package_name`, prioritizing external overrides.
    pub fn lookup(&self, package_name: &str) -> CompatibilityEntry {
        if let Some(custom) = self.overrides.get(package_name) {
            return custom.clone();
        }
        built_in_entry(package_name)
    }
}

/// Returns the known built-in `CosmoDroid` compatibility rating for a given Android package ID.
pub fn lookup_compatibility(package_name: &str) -> CompatibilityBadge {
    built_in_entry(package_name).badge
}

/// Formats a [`CompatibilityBadge`] as a stable `snake_case` string for IPC protocols.
pub const fn compatibility_badge_code(badge: CompatibilityBadge) -> &'static str {
    match badge {
        CompatibilityBadge::Verified => "verified",
        CompatibilityBadge::Playable => "playable",
        CompatibilityBadge::RequiresArmTranslator => "requires_arm_translator",
        CompatibilityBadge::BlockedByAntiCheat => "blocked_by_anti_cheat",
        CompatibilityBadge::Unknown => "unknown",
    }
}

fn built_in_entry(package_name: &str) -> CompatibilityEntry {
    match package_name {
        "org.fdroid.fdroid"
        | "org.videolan.vlc"
        | "org.mozilla.firefox"
        | "org.mozilla.fenix"
        | "org.telegram.messenger"
        | "org.schabi.newpipe"
        | "com.termux"
        | "org.koreader.launcher.fdroid"
        | "net.osmand.plus"
        | "org.wikipedia"
        | "com.fsck.k9"
        | "im.vector.app"
        | "com.discord"
        | "com.spotify.music"
        | "com.netflix.mediaclient" => CompatibilityEntry {
            badge: CompatibilityBadge::Verified,
            note: Some("Native x86_64 veya saf JVM — doğrudan en yüksek hızda çalışır.".into()),
            recommended_gpu: Some("venus".into()),
        },

        "com.mojang.minecraftpe"
        | "com.roblox.client"
        | "com.innersloth.spacemafia"
        | "com.kiloo.subwaysurf"
        | "com.zeptolab.ctr.ads"
        | "com.chucklefish.stardewvalley"
        | "com.and.games505.TerrariaPaid" => CompatibilityEntry {
            badge: CompatibilityBadge::Playable,
            note: Some("VirtIO-GPU Venus veya gfxstream ile akıcı oynanabilir.".into()),
            recommended_gpu: Some("venus".into()),
        },

        "com.miHoYo.GenshinImpact"
        | "com.HoYoverse.hkrpgoversea"
        | "com.kurogame.wutheringwaves.global"
        | "com.supercell.brawlstars"
        | "com.supercell.clashofclans"
        | "com.supercell.clashroyale"
        | "com.YoStarEN.Arknights"
        | "com.nexon.bluearchive" => CompatibilityEntry {
            badge: CompatibilityBadge::RequiresArmTranslator,
            note: Some(
                "Yalnızca ARM64 ikili içerir; isteğe bağlı ARM çevirici overlay katmanı gerekir."
                    .into(),
            ),
            recommended_gpu: Some("venus".into()),
        },

        "com.tencent.ig"
        | "com.pubg.krmobile"
        | "com.activision.callofduty.shooter"
        | "com.riotgames.league.wildrift"
        | "com.nianticlabs.pokemongo" => CompatibilityEntry {
            badge: CompatibilityBadge::BlockedByAntiCheat,
            note: Some(
                "Donanım tabanlı Play Integrity Strong veya çekirdek anti-cheat sanal makineyi engeller."
                    .into(),
            ),
            recommended_gpu: None,
        },

        _ => CompatibilityEntry {
            badge: CompatibilityBadge::Unknown,
            note: None,
            recommended_gpu: None,
        },
    }
}

#[derive(Debug, Deserialize)]
struct CompatibilityFileEnvelope {
    #[serde(default)]
    entries: BTreeMap<String, CompatibilityEntry>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_known_apps_and_anti_cheat_titles() {
        assert_eq!(
            lookup_compatibility("org.videolan.vlc"),
            CompatibilityBadge::Verified
        );
        assert_eq!(
            lookup_compatibility("com.miHoYo.GenshinImpact"),
            CompatibilityBadge::RequiresArmTranslator
        );
        assert_eq!(
            lookup_compatibility("com.tencent.ig"),
            CompatibilityBadge::BlockedByAntiCheat
        );
        assert_eq!(
            lookup_compatibility("com.unknown.example"),
            CompatibilityBadge::Unknown
        );
    }

    #[test]
    fn merges_external_compatibility_json_overrides() {
        let json = r#"{
            "entries": {
                "com.example.newgame": {
                    "badge": "playable",
                    "note": "Tested with Venus Vulkan at 120 FPS",
                    "recommended_gpu": "venus"
                }
            }
        }"#;
        let db = CompatibilityDatabase::from_json_str(json).unwrap();
        let entry = db.lookup("com.example.newgame");
        assert_eq!(entry.badge, CompatibilityBadge::Playable);
        assert_eq!(entry.recommended_gpu.as_deref(), Some("venus"));
        // Built-in entries remain available
        assert_eq!(
            db.lookup("org.videolan.vlc").badge,
            CompatibilityBadge::Verified
        );
    }
}
