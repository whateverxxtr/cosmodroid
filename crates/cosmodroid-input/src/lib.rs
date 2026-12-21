//! Keymapper profile schema (RON & JSON) for keyboard, mouse FPS lock, and gamepad translation.
//!
//! Coordinates are normalized to `[0.0, 1.0]` relative to the Android viewport so profiles
//! work identically across 1080p, 1440p, and 4K displays.

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Errors raised while loading or saving keymapper profiles.
#[derive(Debug, Error)]
pub enum InputError {
    #[error("failed to parse RON keymap profile: {0}")]
    RonParse(#[from] ron::error::SpannedError),

    #[error("failed to serialize RON keymap profile: {0}")]
    RonSerialize(#[from] ron::Error),
}

/// Normalized viewport point (`0.0..=1.0` on both axes).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NormalizedPoint {
    pub x: f32,
    pub y: f32,
}

/// Individual virtual touch or camera control placed over the Android viewport.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ControlBinding {
    /// Virtual analog joystick / WASD movement pad.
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
    /// Wayland relative-pointer FPS camera aim & fire mode.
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
}

/// Per-application keymapper profile serialized as COSMIC-friendly `.ron` files.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeymapProfile {
    pub package_name: String,
    pub profile_name: String,
    pub schema_version: u32,
    pub bindings: Vec<ControlBinding>,
}

impl KeymapProfile {
    /// Generates a starter FPS shooter preset (WASD + Mouse Aim + Jump/Reload).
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
        }
    }

    /// Serializes the profile into pretty-printed RON (native COSMIC config style).
    pub fn to_ron_pretty(&self) -> Result<String, InputError> {
        let pretty = ron::ser::PrettyConfig::new()
            .struct_names(true)
            .separate_tuple_members(true);
        Ok(ron::ser::to_string_pretty(self, pretty)?)
    }

    /// Parses a profile from RON text.
    pub fn from_ron(input: &str) -> Result<Self, InputError> {
        Ok(ron::from_str(input)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fps_profile_round_trips_through_ron() {
        let profile = KeymapProfile::fps_template("com.example.shooter");
        let encoded = profile.to_ron_pretty().unwrap();
        let decoded = KeymapProfile::from_ron(&encoded).unwrap();

        assert_eq!(profile, decoded);
    }
}
