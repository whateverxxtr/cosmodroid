//! Built-in open-source Android app compatibility lookup for `CosmoDroid`.
//!
//! Surfacing anti-cheat and ARM-translation status directly on store cards gives users
//! honest expectations before downloading large APKs.

use crate::CompatibilityBadge;

/// Returns the known `CosmoDroid` compatibility rating for a given Android package ID.
pub fn lookup_compatibility(package_name: &str) -> CompatibilityBadge {
    match package_name {
        // Verified open-source & native x86_64 friendly apps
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
        | "com.netflix.mediaclient" => CompatibilityBadge::Verified,

        // Popular playable titles with native x86_64 or clean OpenGL/Vulkan paths
        "com.mojang.minecraftpe"
        | "com.roblox.client"
        | "com.innersloth.spacemafia"
        | "com.kiloo.subwaysurf"
        | "com.zeptolab.ctr.ads"
        | "com.chucklefish.stardewvalley"
        | "com.and.games505.TerrariaPaid" => CompatibilityBadge::Playable,

        // ARM64-only titles requiring optional translation overlay (libndk_translation / libhoudini)
        "com.miHoYo.GenshinImpact"
        | "com.HoYoverse.hkrpgoversea"
        | "com.kurogame.wutheringwaves.global"
        | "com.supercell.brawlstars"
        | "com.supercell.clashofclans"
        | "com.supercell.clashroyale"
        | "com.YoStarEN.Arknights"
        | "com.nexon.bluearchive" => CompatibilityBadge::RequiresArmTranslator,

        // Titles enforcing hardware-backed Play Integrity Strong or kernel anti-cheat in VMs
        "com.tencent.ig"
        | "com.pubg.krmobile"
        | "com.activision.callofduty.shooter"
        | "com.riotgames.league.wildrift"
        | "com.nianticlabs.pokemongo" => CompatibilityBadge::BlockedByAntiCheat,

        _ => CompatibilityBadge::Unknown,
    }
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
}
