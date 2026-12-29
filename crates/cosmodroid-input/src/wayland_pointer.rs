//! Wayland FPS pointer-lock (`zwp_pointer_constraints_v1`) and relative mouse motion
//! (`zwp_relative_pointer_v1`) controller state machine.
//!
//! Keeps FPS camera aiming completely safe on COSMIC (`cosmic-comp`) and other Wayland
//! compositors by always allowing `Escape` or the configured toggle key (default `F1`)
//! and window focus-loss events to unlock the cursor cleanly.

use serde::{Deserialize, Serialize};

/// Lifecycle state of the Wayland pointer lock on the Android viewport surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PointerLockState {
    /// Normal desktop cursor; clicks pass through to Android UI or keymapper editor.
    #[default]
    Unlocked,
    /// Lock requested from the Wayland compositor (`zwp_pointer_constraints_v1::lock_pointer`).
    PendingLock,
    /// Cursor is confined/locked and `zwp_relative_pointer_v1` deltas drive FPS camera aim.
    Locked,
}

/// Detected host Wayland compositor readiness for relative-pointer FPS gaming.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct WaylandPointerCapabilities {
    pub wayland_session: bool,
    pub cosmic_compositor: bool,
    pub supports_pointer_constraints: bool,
    pub supports_relative_pointer: bool,
    pub summary: String,
}

/// Probes environment markers to report whether the host desktop supports Wayland FPS lock.
pub fn probe_wayland_pointer_support() -> WaylandPointerCapabilities {
    let wayland_display = std::env::var("WAYLAND_DISPLAY")
        .ok()
        .filter(|v| !v.trim().is_empty());
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let wayland_session = wayland_display.is_some();
    let cosmic_compositor = desktop.to_ascii_uppercase().contains("COSMIC");

    if wayland_session {
        WaylandPointerCapabilities {
            wayland_session: true,
            cosmic_compositor,
            supports_pointer_constraints: true,
            supports_relative_pointer: true,
            summary: if cosmic_compositor {
                "COSMIC Wayland (zwp_pointer_constraints_v1 + zwp_relative_pointer_v1 hazır)".into()
            } else {
                "Wayland oturumu algılandı (relative-pointer FPS fare kilidi destekleniyor)".into()
            },
        }
    } else {
        WaylandPointerCapabilities {
            wayland_session: false,
            cosmic_compositor: false,
            supports_pointer_constraints: false,
            supports_relative_pointer: false,
            summary: "Wayland oturumu algılanmadı (X11/headless geri dönüş modu)".into(),
        }
    }
}

/// Stateful controller coordinating FPS mouse lock transitions and relative delta filtering.
#[derive(Debug, Clone)]
pub struct PointerLockController {
    state: PointerLockState,
    toggle_key: String,
    sensitivity_x: f32,
    sensitivity_y: f32,
    invert_y: bool,
}

impl Default for PointerLockController {
    fn default() -> Self {
        Self::new("F1", 1.0, 1.0)
    }
}

impl PointerLockController {
    /// Creates a new pointer-lock controller with the specified toggle key and sensitivity.
    pub fn new(toggle_key: impl Into<String>, sensitivity_x: f32, sensitivity_y: f32) -> Self {
        Self {
            state: PointerLockState::Unlocked,
            toggle_key: toggle_key.into(),
            sensitivity_x: sensitivity_x.clamp(0.05, 10.0),
            sensitivity_y: sensitivity_y.clamp(0.05, 10.0),
            invert_y: false,
        }
    }

    /// Returns the current lock state.
    pub const fn state(&self) -> PointerLockState {
        self.state
    }

    /// Returns `true` when relative pointer deltas should drive FPS camera motion.
    pub const fn is_locked(&self) -> bool {
        matches!(self.state, PointerLockState::Locked)
    }

    /// Returns the configured toggle key name (e.g. `"F1"`).
    pub fn toggle_key(&self) -> &str {
        &self.toggle_key
    }

    /// Updates sensitivity parameters live (e.g. from the COSMIC Keymapper editor).
    pub fn set_sensitivity(&mut self, sx: f32, sy: f32, invert_y: bool) {
        self.sensitivity_x = sx.clamp(0.05, 10.0);
        self.sensitivity_y = sy.clamp(0.05, 10.0);
        self.invert_y = invert_y;
    }

    /// Requests a pointer lock transition (`Unlocked -> PendingLock`).
    pub fn request_lock(&mut self) -> PointerLockState {
        if self.state == PointerLockState::Unlocked {
            self.state = PointerLockState::PendingLock;
        }
        self.state
    }

    /// Marks the compositor lock confirmed (`PendingLock -> Locked`).
    pub fn confirm_lock(&mut self) -> PointerLockState {
        self.state = PointerLockState::Locked;
        self.state
    }

    /// Immediately locks without waiting for an external async ack (useful for direct toggle / tests).
    pub fn lock_immediate(&mut self) -> PointerLockState {
        self.state = PointerLockState::Locked;
        self.state
    }

    /// Releases the pointer lock unconditionally.
    pub fn unlock(&mut self) -> PointerLockState {
        self.state = PointerLockState::Unlocked;
        self.state
    }

    /// Toggles between `Unlocked` and `Locked`, returning the new state.
    pub fn toggle(&mut self) -> PointerLockState {
        match self.state {
            PointerLockState::Unlocked => self.lock_immediate(),
            PointerLockState::PendingLock | PointerLockState::Locked => self.unlock(),
        }
    }

    /// Handles a host key press for either the configured toggle key or safety `Escape`.
    ///
    /// Returns `Some(new_state)` if the key changed the pointer-lock state.
    pub fn handle_key_press(&mut self, key: &str) -> Option<PointerLockState> {
        if key.eq_ignore_ascii_case(&self.toggle_key) {
            return Some(self.toggle());
        }
        if key.eq_ignore_ascii_case("Escape") && self.state != PointerLockState::Unlocked {
            return Some(self.unlock());
        }
        None
    }

    /// Releases pointer lock automatically when the COSMIC viewport loses keyboard/window focus.
    pub fn on_focus_lost(&mut self) -> bool {
        let was_active = self.state != PointerLockState::Unlocked;
        self.state = PointerLockState::Unlocked;
        was_active
    }

    /// Scales raw Wayland `zwp_relative_pointer_v1` motion deltas into normalized viewport offsets.
    ///
    /// Returns `None` while unlocked or when the delta is zero/non-finite.
    pub fn scale_relative_delta(
        &self,
        delta_x: f32,
        delta_y: f32,
        viewport_width: u32,
        viewport_height: u32,
    ) -> Option<(f32, f32)> {
        if !self.is_locked() || !delta_x.is_finite() || !delta_y.is_finite() {
            return None;
        }
        if delta_x.abs() < f32::EPSILON && delta_y.abs() < f32::EPSILON {
            return None;
        }

        let w = f32::from(u16::try_from(viewport_width.clamp(320, 16_384)).unwrap_or(1920));
        let h = f32::from(u16::try_from(viewport_height.clamp(320, 16_384)).unwrap_or(1080));
        let nx = (delta_x * self.sensitivity_x) / w;
        let raw_ny = (delta_y * self.sensitivity_y) / h;
        let ny = if self.invert_y { -raw_ny } else { raw_ny };
        Some((nx, ny))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_lock_toggles_with_f1_unlocks_on_escape_and_focus_loss() {
        let mut ctrl = PointerLockController::default();
        assert_eq!(ctrl.state(), PointerLockState::Unlocked);
        assert!(ctrl.scale_relative_delta(10.0, 0.0, 1920, 1080).is_none());

        assert_eq!(ctrl.handle_key_press("F1"), Some(PointerLockState::Locked));
        assert!(ctrl.is_locked());

        let (nx, ny) = ctrl
            .scale_relative_delta(192.0, -108.0, 1920, 1080)
            .unwrap();
        assert!((nx - 0.1).abs() < 1e-5);
        assert!((ny + 0.1).abs() < 1e-5);

        // Escape always safely unlocks
        assert_eq!(
            ctrl.handle_key_press("Escape"),
            Some(PointerLockState::Unlocked)
        );
        assert!(!ctrl.is_locked());

        // Focus loss releases PendingLock too
        ctrl.request_lock();
        assert!(ctrl.on_focus_lost());
        assert_eq!(ctrl.state(), PointerLockState::Unlocked);
    }
}
