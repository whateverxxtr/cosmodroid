//! Keymapper profile schema (`RON` & `JSON`), 10-slot multi-touch synthesizer, Wayland FPS
//! pointer-lock controller, Linux gamepad engine, and profile repository for `CosmoDroid`.
//!
//! Coordinates are normalized to `[0.0, 1.0]` relative to the Android viewport so profiles
//! work identically across 1080p, 1440p, and 4K displays.

pub mod engine;
pub mod game_presets;
pub mod gamepad;
pub mod macro_recorder;
pub mod multitouch;
pub mod repository;
pub mod wayland_pointer;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use engine::KeymapperEngine;
pub use game_presets::{
    GamePresetMeta, all_game_presets, built_in_game_preset_for, recommended_120fps_hint,
};
pub use gamepad::{
    GamepadBinding, GamepadButton, GamepadDeviceInfo, GamepadLayout, GamepadMapper, GamepadMode,
    apply_radial_deadzone, classify_gamepad_layout, default_fps_gamepad_bindings,
    enumerate_gamepads_in, enumerate_linux_gamepads,
};
pub use macro_recorder::{MacroRecorder, expand_macro_loop, format_macro_step};
pub use multitouch::{
    EvdevEvent, FingerOwner, MAX_TOUCH_SLOTS, MultiTouchSynthesizer, TouchAction, TouchFrame,
    TouchPoint, evdev_codes,
};
pub use repository::{ExportFormat, KeymapRepository};
pub use wayland_pointer::{
    PointerLockController, PointerLockState, WaylandPointerCapabilities,
    probe_wayland_pointer_support,
};

/// Errors raised while loading, parsing, or saving keymapper profiles.
#[derive(Debug, Error)]
pub enum InputError {
    #[error("failed to parse RON keymap profile: {0}")]
    RonParse(#[from] ron::error::SpannedError),

    #[error("failed to serialize RON keymap profile: {0}")]
    RonSerialize(#[from] ron::Error),

    #[error("failed to parse or serialize JSON keymap profile: {0}")]
    Json(#[from] serde_json::Error),

    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("invalid Android package identifier for keymap profile: '{0}'")]
    InvalidPackage(String),

    #[error("no saved keymap profile found for package '{0}'")]
    ProfileNotFound(String),
}

/// Normalized viewport point (`0.0..=1.0` on both axes).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NormalizedPoint {
    pub x: f32,
    pub y: f32,
}

impl NormalizedPoint {
    /// Creates a new [`NormalizedPoint`] clamped into `[0.0, 1.0]`.
    pub const fn new(x: f32, y: f32) -> Self {
        Self {
            x: x.clamp(0.0, 1.0),
            y: y.clamp(0.0, 1.0),
        }
    }

    /// Returns this point clamped to valid normalized viewport bounds `[0.0, 1.0]`.
    #[must_use]
    pub const fn clamped(self) -> Self {
        Self::new(self.x, self.y)
    }

    /// Converts normalized coordinates into integer pixel coordinates for an Android display.
    pub fn to_pixels(self, screen_width: u32, screen_height: u32) -> (u32, u32) {
        let c = self.clamped();
        let w = f32::from(u16::try_from(screen_width.min(16_384)).unwrap_or(1920));
        let h = f32::from(u16::try_from(screen_height.min(16_384)).unwrap_or(1080));
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let px = (c.x * w).round().clamp(0.0, w) as u32;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let py = (c.y * h).round().clamp(0.0, h) as u32;
        (px, py)
    }
}

/// Atomic gesture step executed inside a [`ControlBinding::Macro`] sequence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum MacroStep {
    Tap {
        position: NormalizedPoint,
        hold_ms: u32,
    },
    Swipe {
        from: NormalizedPoint,
        to: NormalizedPoint,
        duration_ms: u32,
    },
    Wait {
        duration_ms: u32,
    },
}

/// Visual glyph category used by the transparent in-game `F2` Keymapper HUD overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudControlKind {
    DPad,
    Tap,
    FpsAim,
    Swipe,
    MobaSkill,
    Macro,
}

/// Individual virtual touch or camera control placed over the Android viewport.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ControlBinding {
    /// Virtual analog joystick / `WASD` movement pad.
    DPad {
        up: String,
        down: String,
        left: String,
        right: String,
        center: NormalizedPoint,
        radius: f32,
    },
    /// Single tap at a normalized screen coordinate.
    Tap {
        key: String,
        position: NormalizedPoint,
        label: Option<String>,
    },
    /// Wayland relative-pointer `FPS` camera aim & fire mode.
    FpsAim {
        toggle_lock_key: String,
        fire_button: String,
        center: NormalizedPoint,
        sensitivity_x: f32,
        sensitivity_y: f32,
    },
    /// Directional swipe gesture (useful for dodge rolls or menus).
    Swipe {
        key: String,
        from: NormalizedPoint,
        to: NormalizedPoint,
        duration_ms: u32,
    },
    /// `MOBA` directional skillshot aimed from `center` toward the live desktop mouse cursor.
    MobaSkillShot {
        key: String,
        center: NormalizedPoint,
        range_radius: f32,
        quick_cast: bool,
        label: Option<String>,
    },
    /// Rapid repeated tap while the bound key is held down.
    RepeatTap {
        key: String,
        position: NormalizedPoint,
        taps_per_sec: u8,
        label: Option<String>,
    },
    /// Multi-step timed combo macro triggered by a single hotkey.
    Macro {
        key: String,
        label: Option<String>,
        steps: Vec<MacroStep>,
    },
}

impl ControlBinding {
    /// Returns the visual [`HudControlKind`] for rendering inside the transparent `F2` HUD.
    #[must_use]
    pub const fn hud_kind(&self) -> HudControlKind {
        match self {
            Self::DPad { .. } => HudControlKind::DPad,
            Self::Tap { .. } | Self::RepeatTap { .. } => HudControlKind::Tap,
            Self::FpsAim { .. } => HudControlKind::FpsAim,
            Self::Swipe { .. } => HudControlKind::Swipe,
            Self::MobaSkillShot { .. } => HudControlKind::MobaSkill,
            Self::Macro { .. } => HudControlKind::Macro,
        }
    }

    /// Returns the normalized anchor point used to position and drag this binding on the HUD.
    #[must_use]
    pub fn primary_position(&self) -> Option<NormalizedPoint> {
        match self {
            Self::DPad { center, .. }
            | Self::FpsAim { center, .. }
            | Self::MobaSkillShot { center, .. } => Some(*center),
            Self::Tap { position, .. } | Self::RepeatTap { position, .. } => Some(*position),
            Self::Swipe { from, .. } => Some(*from),
            Self::Macro { steps, .. } => steps.iter().find_map(|s| match s {
                MacroStep::Tap { position, .. } => Some(*position),
                MacroStep::Swipe { from, .. } => Some(*from),
                MacroStep::Wait { .. } => None,
            }),
        }
    }

    /// Updates the normalized anchor point of this binding (used by live `F2` HUD drag-and-drop).
    pub fn set_primary_position(&mut self, pos: NormalizedPoint) {
        let clamped = pos.clamped();
        match self {
            Self::DPad { center, .. }
            | Self::FpsAim { center, .. }
            | Self::MobaSkillShot { center, .. } => *center = clamped,
            Self::Tap { position, .. } | Self::RepeatTap { position, .. } => *position = clamped,
            Self::Swipe { from, to, .. } => {
                let dx = to.x - from.x;
                let dy = to.y - from.y;
                *from = clamped;
                *to = NormalizedPoint::new(clamped.x + dx, clamped.y + dy);
            }
            Self::Macro { steps, .. } => {
                if let Some(first_pt) = steps.iter_mut().find_map(|s| match s {
                    MacroStep::Tap { position, .. } => Some(position),
                    MacroStep::Swipe { from, .. } => Some(from),
                    MacroStep::Wait { .. } => None,
                }) {
                    *first_pt = clamped;
                }
            }
        }
    }

    /// Returns a compact uppercase keycap badge string (e.g. `"WASD"`, `"SPC"`, `"Q"`, `"F1"`).
    #[must_use]
    pub fn short_key_label(&self) -> String {
        match self {
            Self::DPad { .. } => "WASD".into(),
            Self::FpsAim {
                toggle_lock_key, ..
            } => compact_key_badge(toggle_lock_key),
            Self::Tap { key, .. }
            | Self::Swipe { key, .. }
            | Self::MobaSkillShot { key, .. }
            | Self::RepeatTap { key, .. }
            | Self::Macro { key, .. } => compact_key_badge(key),
        }
    }

    /// Returns a concise human-readable summary for the COSMIC Keymapper editor and CLI.
    pub fn summary(&self) -> String {
        match self {
            Self::DPad {
                up,
                down,
                left,
                right,
                center,
                radius,
            } => format!(
                "D-Pad ({up}/{left}/{down}/{right}) @ ({:.2}, {:.2}) r={radius:.2}",
                center.x, center.y
            ),
            Self::Tap {
                key,
                position,
                label,
            } => format!(
                "Tap [{key}] {} @ ({:.2}, {:.2})",
                label.as_deref().unwrap_or("Touch"),
                position.x,
                position.y
            ),
            Self::FpsAim {
                toggle_lock_key,
                fire_button,
                center,
                sensitivity_x,
                sensitivity_y,
            } => format!(
                "FPS Aim [Lock:{toggle_lock_key}, Fire:{fire_button}] @ ({:.2}, {:.2}) sens=({sensitivity_x:.1}, {sensitivity_y:.1})",
                center.x, center.y
            ),
            Self::Swipe {
                key,
                from,
                to,
                duration_ms,
            } => format!(
                "Swipe [{key}] ({:.2},{:.2})->({:.2},{:.2}) {duration_ms}ms",
                from.x, from.y, to.x, to.y
            ),
            Self::MobaSkillShot {
                key,
                center,
                range_radius,
                quick_cast,
                label,
            } => format!(
                "MOBA Skill [{key}] {} @ ({:.2}, {:.2}) r={range_radius:.2}{}",
                label.as_deref().unwrap_or("Skill"),
                center.x,
                center.y,
                if *quick_cast { " [quick]" } else { "" }
            ),
            Self::RepeatTap {
                key,
                position,
                taps_per_sec,
                label,
            } => format!(
                "RepeatTap [{key}] {} @ ({:.2}, {:.2}) ({taps_per_sec}/s)",
                label.as_deref().unwrap_or("Turbo"),
                position.x,
                position.y
            ),
            Self::Macro { key, label, steps } => format!(
                "Macro [{key}] {} ({} step(s))",
                label.as_deref().unwrap_or("Combo"),
                steps.len()
            ),
        }
    }
}

fn compact_key_badge(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(ch) = trimmed.strip_prefix("Key") {
        return ch.to_ascii_uppercase();
    }
    if let Some(d) = trimmed.strip_prefix("Digit") {
        return d.to_string();
    }
    match trimmed {
        "Space" => "SPC".into(),
        "ShiftLeft" | "ShiftRight" => "SHF".into(),
        "ControlLeft" | "ControlRight" => "CTL".into(),
        "MouseLeft" => "LMB".into(),
        "MouseRight" => "RMB".into(),
        other => other
            .chars()
            .take(4)
            .collect::<String>()
            .to_ascii_uppercase(),
    }
}

/// Built-in starter preset archetype for generating new game profiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeymapPresetKind {
    Fps,
    Moba,
    Rpg,
}

impl KeymapPresetKind {
    /// Parses a preset slug (`fps`, `moba`, `rpg`) case-insensitively.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "fps" | "shooter" => Some(Self::Fps),
            "moba" | "arena" => Some(Self::Moba),
            "rpg" | "action" => Some(Self::Rpg),
            _ => None,
        }
    }
}

/// Per-application keymapper profile serialized as COSMIC-friendly `.ron` or community `.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeymapProfile {
    pub package_name: String,
    pub profile_name: String,
    pub schema_version: u32,
    pub bindings: Vec<ControlBinding>,
    #[serde(default)]
    pub gamepad_mode: GamepadMode,
    #[serde(default)]
    pub gamepad_bindings: Vec<GamepadBinding>,
    /// Enable MOBA right-click cursor steering around the D-Pad center.
    #[serde(default)]
    pub moba_right_click_move: bool,
}

impl KeymapProfile {
    /// Generates a built-in starter profile for the requested [`KeymapPresetKind`].
    pub fn from_preset(package_name: impl Into<String>, kind: KeymapPresetKind) -> Self {
        match kind {
            KeymapPresetKind::Fps => Self::fps_template(package_name),
            KeymapPresetKind::Moba => Self::moba_template(package_name),
            KeymapPresetKind::Rpg => Self::rpg_template(package_name),
        }
    }

    /// Generates a starter `FPS` shooter preset (`WASD` + Mouse Aim + Jump/Reload + Gamepad).
    pub fn fps_template(package_name: impl Into<String>) -> Self {
        Self {
            package_name: package_name.into(),
            profile_name: "FPS Default (WASD + Mouse)".into(),
            schema_version: 1,
            bindings: vec![
                ControlBinding::DPad {
                    up: "KeyW".into(),
                    down: "KeyS".into(),
                    left: "KeyA".into(),
                    right: "KeyD".into(),
                    center: NormalizedPoint { x: 0.16, y: 0.75 },
                    radius: 0.10,
                },
                ControlBinding::FpsAim {
                    toggle_lock_key: "F1".into(),
                    fire_button: "MouseLeft".into(),
                    center: NormalizedPoint { x: 0.65, y: 0.50 },
                    sensitivity_x: 1.0,
                    sensitivity_y: 1.0,
                },
                ControlBinding::Tap {
                    key: "Space".into(),
                    position: NormalizedPoint { x: 0.90, y: 0.72 },
                    label: Some("Jump".into()),
                },
                ControlBinding::Tap {
                    key: "KeyR".into(),
                    position: NormalizedPoint { x: 0.82, y: 0.84 },
                    label: Some("Reload".into()),
                },
            ],
            gamepad_mode: GamepadMode::TouchMapped,
            gamepad_bindings: default_fps_gamepad_bindings(),
            moba_right_click_move: false,
        }
    }

    /// Generates a starter `MOBA` preset (`WASD` movement + `Q`/`E`/`R` cursor-aimed skillshots).
    pub fn moba_template(package_name: impl Into<String>) -> Self {
        Self {
            package_name: package_name.into(),
            profile_name: "MOBA Arena (WASD + Skillshots)".into(),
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
                ControlBinding::MobaSkillShot {
                    key: "KeyQ".into(),
                    center: NormalizedPoint::new(0.76, 0.84),
                    range_radius: 0.08,
                    quick_cast: false,
                    label: Some("Skill 1".into()),
                },
                ControlBinding::MobaSkillShot {
                    key: "KeyE".into(),
                    center: NormalizedPoint::new(0.81, 0.70),
                    range_radius: 0.08,
                    quick_cast: false,
                    label: Some("Skill 2".into()),
                },
                ControlBinding::MobaSkillShot {
                    key: "KeyR".into(),
                    center: NormalizedPoint::new(0.89, 0.59),
                    range_radius: 0.09,
                    quick_cast: true,
                    label: Some("Ultimate".into()),
                },
                ControlBinding::Tap {
                    key: "Space".into(),
                    position: NormalizedPoint::new(0.89, 0.83),
                    label: Some("Basic Attack".into()),
                },
            ],
            gamepad_mode: GamepadMode::TouchMapped,
            gamepad_bindings: default_fps_gamepad_bindings(),
            moba_right_click_move: true,
        }
    }

    /// Generates a starter Action `RPG` preset (`WASD` + Dodge swipe + 4 skill hotkeys).
    pub fn rpg_template(package_name: impl Into<String>) -> Self {
        Self {
            package_name: package_name.into(),
            profile_name: "Action RPG (WASD + Dodge + Skills)".into(),
            schema_version: 1,
            bindings: vec![
                ControlBinding::DPad {
                    up: "KeyW".into(),
                    down: "KeyS".into(),
                    left: "KeyA".into(),
                    right: "KeyD".into(),
                    center: NormalizedPoint::new(0.16, 0.76),
                    radius: 0.11,
                },
                ControlBinding::Swipe {
                    key: "ShiftLeft".into(),
                    from: NormalizedPoint::new(0.86, 0.82),
                    to: NormalizedPoint::new(0.92, 0.76),
                    duration_ms: 90,
                },
                ControlBinding::Tap {
                    key: "Digit1".into(),
                    position: NormalizedPoint::new(0.75, 0.84),
                    label: Some("Ability 1".into()),
                },
                ControlBinding::Tap {
                    key: "Digit2".into(),
                    position: NormalizedPoint::new(0.80, 0.72),
                    label: Some("Ability 2".into()),
                },
                ControlBinding::Tap {
                    key: "Digit3".into(),
                    position: NormalizedPoint::new(0.87, 0.62),
                    label: Some("Burst".into()),
                },
                ControlBinding::Tap {
                    key: "KeyF".into(),
                    position: NormalizedPoint::new(0.68, 0.56),
                    label: Some("Interact".into()),
                },
            ],
            gamepad_mode: GamepadMode::TouchMapped,
            gamepad_bindings: default_fps_gamepad_bindings(),
            moba_right_click_move: false,
        }
    }

    /// Serializes the profile into pretty-printed `RON` (native COSMIC config style).
    pub fn to_ron_pretty(&self) -> Result<String, InputError> {
        let pretty = ron::ser::PrettyConfig::new()
            .struct_names(true)
            .separate_tuple_members(true);
        Ok(ron::ser::to_string_pretty(self, pretty)?)
    }

    /// Parses a profile from `RON` text.
    pub fn from_ron(input: &str) -> Result<Self, InputError> {
        Ok(ron::from_str(input)?)
    }

    /// Serializes the profile into pretty-printed community `JSON`.
    pub fn to_json_pretty(&self) -> Result<String, InputError> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    /// Parses a profile from community `JSON`.
    pub fn from_json(input: &str) -> Result<Self, InputError> {
        Ok(serde_json::from_str(input)?)
    }

    /// Automatically parses either `JSON` (if input begins with `{`) or `RON`.
    pub fn parse_auto(input: &str) -> Result<Self, InputError> {
        if input.trim_start().starts_with('{') {
            Self::from_json(input)
        } else {
            Self::from_ron(input)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fps_moba_and_rpg_profiles_round_trip_through_ron_and_json() {
        for kind in [
            KeymapPresetKind::Fps,
            KeymapPresetKind::Moba,
            KeymapPresetKind::Rpg,
        ] {
            let profile = KeymapProfile::from_preset("com.example.game", kind);
            let ron_str = profile.to_ron_pretty().unwrap();
            assert_eq!(KeymapProfile::from_ron(&ron_str).unwrap(), profile);

            let json_str = profile.to_json_pretty().unwrap();
            assert_eq!(KeymapProfile::parse_auto(&json_str).unwrap(), profile);
        }
    }
}
