//! Curated per-game pro keymapper presets and 120 FPS device profile recommendations.
//!
//! Automatically matched when launching popular Android games so users get immediate
//! PC-grade WASD, FPS mouse aim, MOBA right-click movement, and skillshot bindings.

use crate::gamepad::{GamepadMode, default_fps_gamepad_bindings};
use crate::{ControlBinding, KeymapProfile, NormalizedPoint};

/// Metadata describing a built-in curated game preset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GamePresetMeta {
    pub package_name: &'static str,
    pub display_name: &'static str,
    pub genre_badge: &'static str,
    pub target_fps: u32,
    pub recommended_device_id: &'static str,
}

/// Returns the catalog of all curated built-in game presets.
#[must_use]
pub fn all_game_presets() -> Vec<GamePresetMeta> {
    vec![
        GamePresetMeta {
            package_name: "com.supercell.brawlstars",
            display_name: "Brawl Stars",
            genre_badge: "MOBA • 120 FPS",
            target_fps: 120,
            recommended_device_id: "asus-rog-phone-9",
        },
        GamePresetMeta {
            package_name: "com.tencent.ig",
            display_name: "PUBG Mobile",
            genre_badge: "FPS • 120 FPS",
            target_fps: 120,
            recommended_device_id: "asus-rog-phone-9",
        },
        GamePresetMeta {
            package_name: "com.activision.callofduty.shooter",
            display_name: "Call of Duty: Mobile",
            genre_badge: "FPS • 120 FPS",
            target_fps: 120,
            recommended_device_id: "asus-rog-phone-9",
        },
        GamePresetMeta {
            package_name: "com.dts.freefiremax",
            display_name: "Free Fire MAX",
            genre_badge: "FPS • 90 FPS",
            target_fps: 90,
            recommended_device_id: "asus-rog-phone-9",
        },
        GamePresetMeta {
            package_name: "com.mobile.legends",
            display_name: "Mobile Legends",
            genre_badge: "MOBA • 120 FPS",
            target_fps: 120,
            recommended_device_id: "asus-rog-phone-9",
        },
        GamePresetMeta {
            package_name: "com.miHoYo.GenshinImpact",
            display_name: "Genshin Impact",
            genre_badge: "RPG • 60 FPS",
            target_fps: 60,
            recommended_device_id: "asus-rog-phone-9",
        },
        GamePresetMeta {
            package_name: "com.roblox.client",
            display_name: "Roblox",
            genre_badge: "Action • 120 FPS",
            target_fps: 120,
            recommended_device_id: "asus-rog-phone-9",
        },
    ]
}

/// Returns the curated [`KeymapProfile`] for a known Android package name, if available.
#[must_use]
pub fn built_in_game_preset_for(package_name: &str) -> Option<KeymapProfile> {
    let pkg = package_name.trim();
    match pkg {
        "com.supercell.brawlstars" => Some(brawl_stars_profile()),
        "com.tencent.ig" | "com.pubg.krmobile" | "com.vng.pubgmobile" => {
            Some(pubg_mobile_profile(pkg))
        }
        "com.activision.callofduty.shooter" => Some(cod_mobile_profile()),
        "com.dts.freefiremax" | "com.dts.freefireth" => Some(free_fire_profile(pkg)),
        "com.mobile.legends" | "com.riotgames.league.wildrift" => Some(moba_arena_pro_profile(pkg)),
        "com.miHoYo.GenshinImpact" => Some(genshin_profile()),
        "com.roblox.client" => Some(roblox_profile()),
        _ => None,
    }
}

/// Returns recommended `(device_profile_id, target_fps)` for unlocking high frame rates.
#[must_use]
pub fn recommended_120fps_hint(package_name: &str) -> Option<(&'static str, u32)> {
    all_game_presets()
        .into_iter()
        .find(|m| m.package_name == package_name)
        .map(|m| (m.recommended_device_id, m.target_fps))
}

fn brawl_stars_profile() -> KeymapProfile {
    KeymapProfile {
        package_name: "com.supercell.brawlstars".into(),
        profile_name: "Brawl Stars Pro (WASD + Sağ-Tık + Q/E/F)".into(),
        schema_version: 1,
        bindings: vec![
            ControlBinding::DPad {
                up: "KeyW".into(),
                down: "KeyS".into(),
                left: "KeyA".into(),
                right: "KeyD".into(),
                center: NormalizedPoint::new(0.15, 0.74),
                radius: 0.10,
            },
            ControlBinding::MobaSkillShot {
                key: "Space".into(),
                center: NormalizedPoint::new(0.86, 0.72),
                range_radius: 0.09,
                quick_cast: true,
                label: Some("Ateş".into()),
            },
            ControlBinding::MobaSkillShot {
                key: "KeyE".into(),
                center: NormalizedPoint::new(0.76, 0.78),
                range_radius: 0.09,
                quick_cast: false,
                label: Some("Süper".into()),
            },
            ControlBinding::Tap {
                key: "KeyF".into(),
                position: NormalizedPoint::new(0.85, 0.88),
                label: Some("Aksesuar".into()),
            },
            ControlBinding::Tap {
                key: "KeyQ".into(),
                position: NormalizedPoint::new(0.73, 0.89),
                label: Some("Hiperşarj".into()),
            },
        ],
        gamepad_mode: GamepadMode::TouchMapped,
        gamepad_bindings: default_fps_gamepad_bindings(),
        moba_right_click_move: true,
    }
}

fn pubg_mobile_profile(pkg: &str) -> KeymapProfile {
    KeymapProfile {
        package_name: pkg.into(),
        profile_name: "PUBG Mobile 120 FPS (WASD + F1 Nişan)".into(),
        schema_version: 1,
        bindings: vec![
            ControlBinding::DPad {
                up: "KeyW".into(),
                down: "KeyS".into(),
                left: "KeyA".into(),
                right: "KeyD".into(),
                center: NormalizedPoint::new(0.16, 0.74),
                radius: 0.11,
            },
            ControlBinding::FpsAim {
                toggle_lock_key: "F1".into(),
                fire_button: "MouseLeft".into(),
                center: NormalizedPoint::new(0.62, 0.48),
                sensitivity_x: 1.1,
                sensitivity_y: 1.1,
            },
            ControlBinding::Tap {
                key: "Space".into(),
                position: NormalizedPoint::new(0.92, 0.67),
                label: Some("Zıpla".into()),
            },
            ControlBinding::Tap {
                key: "KeyC".into(),
                position: NormalizedPoint::new(0.88, 0.83),
                label: Some("Eğil".into()),
            },
            ControlBinding::Tap {
                key: "KeyR".into(),
                position: NormalizedPoint::new(0.78, 0.84),
                label: Some("Şarjör".into()),
            },
            ControlBinding::Tap {
                key: "KeyF".into(),
                position: NormalizedPoint::new(0.68, 0.54),
                label: Some("Al / Bin".into()),
            },
            ControlBinding::Tap {
                key: "Tab".into(),
                position: NormalizedPoint::new(0.08, 0.86),
                label: Some("Çanta".into()),
            },
        ],
        gamepad_mode: GamepadMode::TouchMapped,
        gamepad_bindings: default_fps_gamepad_bindings(),
        moba_right_click_move: false,
    }
}

fn cod_mobile_profile() -> KeymapProfile {
    let mut prof = pubg_mobile_profile("com.activision.callofduty.shooter");
    prof.profile_name = "COD Mobile 120 FPS (WASD + F1 Nişan)".into();
    prof.bindings.push(ControlBinding::Tap {
        key: "KeyG".into(),
        position: NormalizedPoint::new(0.69, 0.86),
        label: Some("Bomba".into()),
    });
    prof
}

fn free_fire_profile(pkg: &str) -> KeymapProfile {
    let mut prof = pubg_mobile_profile(pkg);
    prof.profile_name = "Free Fire MAX Pro (WASD + F1 Nişan)".into();
    prof
}

fn moba_arena_pro_profile(pkg: &str) -> KeymapProfile {
    let mut prof = KeymapProfile::moba_template(pkg);
    prof.profile_name = "MOBA Pro (Sağ-Tık Hareket + Q/E/R)".into();
    prof.moba_right_click_move = true;
    prof
}

fn genshin_profile() -> KeymapProfile {
    let mut prof = KeymapProfile::rpg_template("com.miHoYo.GenshinImpact");
    prof.profile_name = "Genshin Impact PC (WASD + F1 Kamera + E/Q)".into();
    prof.bindings.push(ControlBinding::FpsAim {
        toggle_lock_key: "F1".into(),
        fire_button: "MouseLeft".into(),
        center: NormalizedPoint::new(0.60, 0.48),
        sensitivity_x: 1.0,
        sensitivity_y: 1.0,
    });
    prof
}

fn roblox_profile() -> KeymapProfile {
    KeymapProfile {
        package_name: "com.roblox.client".into(),
        profile_name: "Roblox PC (WASD + Zıpla + F1 Kamera)".into(),
        schema_version: 1,
        bindings: vec![
            ControlBinding::DPad {
                up: "KeyW".into(),
                down: "KeyS".into(),
                left: "KeyA".into(),
                right: "KeyD".into(),
                center: NormalizedPoint::new(0.15, 0.76),
                radius: 0.10,
            },
            ControlBinding::FpsAim {
                toggle_lock_key: "F1".into(),
                fire_button: "MouseLeft".into(),
                center: NormalizedPoint::new(0.64, 0.46),
                sensitivity_x: 1.0,
                sensitivity_y: 1.0,
            },
            ControlBinding::Tap {
                key: "Space".into(),
                position: NormalizedPoint::new(0.90, 0.78),
                label: Some("Zıpla".into()),
            },
        ],
        gamepad_mode: GamepadMode::TouchMapped,
        gamepad_bindings: default_fps_gamepad_bindings(),
        moba_right_click_move: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curated_game_presets_cover_brawl_stars_and_pubg_with_120fps_hints() {
        let brawl = built_in_game_preset_for("com.supercell.brawlstars").unwrap();
        assert!(brawl.moba_right_click_move);
        assert!(brawl.bindings.len() >= 4);

        let pubg = built_in_game_preset_for("com.tencent.ig").unwrap();
        assert!(!pubg.moba_right_click_move);
        assert_eq!(
            recommended_120fps_hint("com.tencent.ig"),
            Some(("asus-rog-phone-9", 120))
        );
        assert!(all_game_presets().len() >= 7);
    }
}
