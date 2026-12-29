//! Linux Gamepad enumerator (`/sys/class/input/js*`) and dual-mode (`TouchMapped` vs
//! `NativePassthrough`) controller-to-touch mapper for Xbox, `DualSense`, and Switch Pro pads.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::NormalizedPoint;
use crate::multitouch::{FingerOwner, MultiTouchSynthesizer, TouchPoint};

/// Known gamepad hardware layout families recognized by USB vendor/product IDs or name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GamepadLayout {
    Xbox,
    DualSense,
    SwitchPro,
    Generic,
}

impl GamepadLayout {
    /// Human-readable controller family label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Xbox => "Xbox",
            Self::DualSense => "PlayStation DualSense",
            Self::SwitchPro => "Nintendo Switch Pro",
            Self::Generic => "Standard Gamepad",
        }
    }
}

/// Operating mode determining whether gamepad events are passed straight to Android
/// (`NativePassthrough`) or translated into touch gestures for touch-only games (`TouchMapped`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GamepadMode {
    /// Translates analog sticks and face/shoulder buttons into virtual Android multi-touch events.
    #[default]
    TouchMapped,
    /// Forwards controller events directly to the VM (`virtio-input` native gamepad).
    NativePassthrough,
}

/// Standard cross-controller button identifiers (following W3C / SDL standard layout).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GamepadButton {
    /// Xbox A / `PlayStation` Cross / Nintendo B.
    South,
    /// Xbox B / `PlayStation` Circle / Nintendo A.
    East,
    /// Xbox X / `PlayStation` Square / Nintendo Y.
    West,
    /// Xbox Y / `PlayStation` Triangle / Nintendo X.
    North,
    LeftBumper,
    RightBumper,
    LeftTrigger,
    RightTrigger,
    LeftStickPress,
    RightStickPress,
    Start,
    Select,
    DpadUp,
    DpadDown,
    DpadLeft,
    DpadRight,
}

impl GamepadButton {
    /// Stable lowercase identifier used in finger ownership and UI display.
    pub const fn code(self) -> &'static str {
        match self {
            Self::South => "south",
            Self::East => "east",
            Self::West => "west",
            Self::North => "north",
            Self::LeftBumper => "lb",
            Self::RightBumper => "rb",
            Self::LeftTrigger => "lt",
            Self::RightTrigger => "rt",
            Self::LeftStickPress => "l3",
            Self::RightStickPress => "r3",
            Self::Start => "start",
            Self::Select => "select",
            Self::DpadUp => "dpad_up",
            Self::DpadDown => "dpad_down",
            Self::DpadLeft => "dpad_left",
            Self::DpadRight => "dpad_right",
        }
    }
}

/// Touch action mapped to a gamepad button when [`GamepadMode::TouchMapped`] is active.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GamepadBinding {
    pub button: GamepadButton,
    pub position: NormalizedPoint,
    pub label: Option<String>,
}

/// Metadata describing a connected Linux gamepad discovered from `/sys/class/input/js*`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GamepadDeviceInfo {
    pub id: String,
    pub name: String,
    pub vendor_id: Option<u16>,
    pub product_id: Option<u16>,
    pub device_path: String,
    pub layout: GamepadLayout,
}

/// Scans `/sys/class/input/js*` on the Linux host and returns all connected gamepads.
pub fn enumerate_linux_gamepads() -> Vec<GamepadDeviceInfo> {
    enumerate_gamepads_in(Path::new("/sys/class/input"))
}

/// Scans an arbitrary sysfs input directory (testable without physical hardware).
pub fn enumerate_gamepads_in(sysfs_input_dir: &Path) -> Vec<GamepadDeviceInfo> {
    let Ok(entries) = fs::read_dir(sysfs_input_dir) else {
        return Vec::new();
    };

    let mut devices = Vec::new();
    for entry in entries.flatten() {
        let fname = entry.file_name();
        let Some(name_str) = fname.to_str() else {
            continue;
        };
        if !name_str.starts_with("js") || !name_str[2..].chars().all(|c| c.is_ascii_digit()) {
            continue;
        }

        let dev_dir = entry.path().join("device");
        let display_name = fs::read_to_string(dev_dir.join("name"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("Linux Gamepad ({name_str})"));
        let vendor_id = read_hex_u16(&dev_dir.join("id/vendor"));
        let product_id = read_hex_u16(&dev_dir.join("id/product"));
        let layout = classify_gamepad_layout(vendor_id, &display_name);

        devices.push(GamepadDeviceInfo {
            id: name_str.to_string(),
            name: display_name,
            vendor_id,
            product_id,
            device_path: format!("/dev/input/{name_str}"),
            layout,
        });
    }

    devices.sort_by(|a, b| a.id.cmp(&b.id));
    devices
}

/// Classifies controller layout family from USB vendor ID and device name.
pub fn classify_gamepad_layout(vendor_id: Option<u16>, name: &str) -> GamepadLayout {
    let lower = name.to_ascii_lowercase();
    if vendor_id == Some(0x054c)
        || lower.contains("dualsense")
        || lower.contains("dualshock")
        || lower.contains("playstation")
    {
        return GamepadLayout::DualSense;
    }
    if vendor_id == Some(0x057e) || lower.contains("nintendo") || lower.contains("switch") {
        return GamepadLayout::SwitchPro;
    }
    if vendor_id == Some(0x045e) || lower.contains("xbox") || lower.contains("x-box") {
        return GamepadLayout::Xbox;
    }
    GamepadLayout::Generic
}

/// Applies circular radial deadzone filtering to an analog stick vector (`-1.0..=1.0`).
///
/// Inside `deadzone`, returns `(0.0, 0.0)`. Outside, rescales smoothly from `0.0` to `1.0`.
pub fn apply_radial_deadzone(x: f32, y: f32, deadzone: f32) -> (f32, f32) {
    let dz = deadzone.clamp(0.0, 0.85);
    let cx = x.clamp(-1.0, 1.0);
    let cy = y.clamp(-1.0, 1.0);
    let mag = cx.hypot(cy);
    if mag <= dz || mag <= f32::EPSILON {
        return (0.0, 0.0);
    }
    let clamped_mag = mag.min(1.0);
    let scaled = (clamped_mag - dz) / (1.0 - dz);
    ((cx / mag) * scaled, (cy / mag) * scaled)
}

/// Translates live gamepad analog stick and button inputs into [`TouchPoint`] updates.
#[derive(Debug, Clone)]
pub struct GamepadMapper {
    pub mode: GamepadMode,
    pub deadzone: f32,
    pub left_stick_center: NormalizedPoint,
    pub left_stick_radius: f32,
    pub right_stick_center: NormalizedPoint,
    pub right_stick_radius: f32,
    pub bindings: Vec<GamepadBinding>,
}

impl Default for GamepadMapper {
    fn default() -> Self {
        Self {
            mode: GamepadMode::TouchMapped,
            deadzone: 0.15,
            left_stick_center: NormalizedPoint::new(0.16, 0.75),
            left_stick_radius: 0.10,
            right_stick_center: NormalizedPoint::new(0.70, 0.52),
            right_stick_radius: 0.12,
            bindings: default_fps_gamepad_bindings(),
        }
    }
}

impl GamepadMapper {
    /// Translates left-stick `(x, y)` axes (`-1.0..=1.0`) into virtual joystick touch movement.
    pub fn on_left_stick(
        &self,
        x: f32,
        y: f32,
        synth: &mut MultiTouchSynthesizer,
    ) -> Option<TouchPoint> {
        if self.mode != GamepadMode::TouchMapped {
            return None;
        }
        let owner = FingerOwner::DPad;
        let (dx, dy) = apply_radial_deadzone(x, y, self.deadzone);
        if dx == 0.0 && dy == 0.0 {
            return synth.release(&owner);
        }
        let target = NormalizedPoint::new(
            self.left_stick_center.x + dx * self.left_stick_radius,
            self.left_stick_center.y + dy * self.left_stick_radius,
        );
        synth.move_to(owner, target)
    }

    /// Translates right-stick `(x, y)` axes (`-1.0..=1.0`) into virtual camera drag touch movement.
    pub fn on_right_stick(
        &self,
        x: f32,
        y: f32,
        synth: &mut MultiTouchSynthesizer,
    ) -> Option<TouchPoint> {
        if self.mode != GamepadMode::TouchMapped {
            return None;
        }
        let owner = FingerOwner::FpsCamera;
        let (dx, dy) = apply_radial_deadzone(x, y, self.deadzone);
        if dx == 0.0 && dy == 0.0 {
            return synth.release(&owner);
        }
        let target = NormalizedPoint::new(
            self.right_stick_center.x + dx * self.right_stick_radius,
            self.right_stick_center.y + dy * self.right_stick_radius,
        );
        synth.move_to(owner, target)
    }

    /// Translates a gamepad button press/release into its mapped virtual screen tap.
    pub fn on_button(
        &self,
        button: GamepadButton,
        pressed: bool,
        synth: &mut MultiTouchSynthesizer,
    ) -> Option<TouchPoint> {
        if self.mode != GamepadMode::TouchMapped {
            return None;
        }
        let binding = self.bindings.iter().find(|b| b.button == button)?;
        let owner = FingerOwner::Gamepad(button.code().to_string());
        if pressed {
            synth.press(owner, binding.position)
        } else {
            synth.release(&owner)
        }
    }
}

/// Starter Xbox/DualSense touch mapping for FPS & action games.
pub fn default_fps_gamepad_bindings() -> Vec<GamepadBinding> {
    vec![
        GamepadBinding {
            button: GamepadButton::South,
            position: NormalizedPoint::new(0.90, 0.72),
            label: Some("Jump (A/Cross)".into()),
        },
        GamepadBinding {
            button: GamepadButton::West,
            position: NormalizedPoint::new(0.82, 0.84),
            label: Some("Reload (X/Square)".into()),
        },
        GamepadBinding {
            button: GamepadButton::RightTrigger,
            position: NormalizedPoint::new(0.86, 0.56),
            label: Some("Fire (RT/R2)".into()),
        },
        GamepadBinding {
            button: GamepadButton::LeftTrigger,
            position: NormalizedPoint::new(0.76, 0.56),
            label: Some("ADS (LT/L2)".into()),
        },
    ]
}

fn read_hex_u16(path: &Path) -> Option<u16> {
    let raw = fs::read_to_string(path).ok()?;
    u16::from_str_radix(raw.trim().trim_start_matches("0x"), 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::multitouch::TouchAction;
    use uuid::Uuid;

    #[test]
    fn enumerates_synthetic_sysfs_xbox_and_dualsense_gamepads() {
        let root = std::env::temp_dir().join(format!("cd-gp-{}", Uuid::new_v4()));
        let js0 = root.join("js0/device/id");
        let js1 = root.join("js1/device/id");
        fs::create_dir_all(&js0).unwrap();
        fs::create_dir_all(&js1).unwrap();

        fs::write(
            root.join("js0/device/name"),
            "Sony DualSense Wireless Controller\n",
        )
        .unwrap();
        fs::write(js0.join("vendor"), "054c\n").unwrap();
        fs::write(js0.join("product"), "0ce6\n").unwrap();

        fs::write(
            root.join("js1/device/name"),
            "Microsoft Xbox Series X Controller\n",
        )
        .unwrap();
        fs::write(js1.join("vendor"), "045e\n").unwrap();
        fs::write(js1.join("product"), "0b12\n").unwrap();

        let pads = enumerate_gamepads_in(&root);
        assert_eq!(pads.len(), 2);
        assert_eq!(pads[0].layout, GamepadLayout::DualSense);
        assert_eq!(pads[0].vendor_id, Some(0x054c));
        assert_eq!(pads[1].layout, GamepadLayout::Xbox);
        assert_eq!(pads[1].device_path, "/dev/input/js1");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn radial_deadzone_and_touch_mapper_handle_sticks_and_buttons() {
        assert_eq!(apply_radial_deadzone(0.05, -0.05, 0.15), (0.0, 0.0));
        let (dx, dy) = apply_radial_deadzone(1.0, 0.0, 0.15);
        assert!((dx - 1.0).abs() < 1e-5);
        assert!(dy.abs() < 1e-5);

        let mapper = GamepadMapper::default();
        let mut synth = MultiTouchSynthesizer::new();

        let stick = mapper.on_left_stick(1.0, 0.0, &mut synth).unwrap();
        assert_eq!(stick.action, TouchAction::Down);
        assert!((stick.position.x - 0.26).abs() < 1e-4);

        let jump = mapper
            .on_button(GamepadButton::South, true, &mut synth)
            .unwrap();
        assert_ne!(jump.slot, stick.slot);
        assert_eq!(synth.active_count(), 2);

        // Native passthrough suppresses virtual touch synthesis
        let mut passthrough = mapper.clone();
        passthrough.mode = GamepadMode::NativePassthrough;
        assert!(
            passthrough
                .on_button(GamepadButton::East, true, &mut synth)
                .is_none()
        );
    }
}
