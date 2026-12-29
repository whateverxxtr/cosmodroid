//! Stateful runtime Keymapper engine translating host keyboard, Wayland relative mouse,
//! and gamepad inputs into collision-free 10-slot Android multi-touch frames.

use std::collections::HashSet;

use crate::gamepad::{GamepadButton, GamepadMapper, GamepadMode};
use crate::multitouch::{FingerOwner, MultiTouchSynthesizer, TouchFrame, TouchPoint};
use crate::repository::KeymapRepository;
use crate::wayland_pointer::{PointerLockController, PointerLockState};
use crate::{ControlBinding, InputError, KeymapProfile, MacroStep, NormalizedPoint};

const FPS_EDGE_MIN: f32 = 0.08;
const FPS_EDGE_MAX: f32 = 0.92;

/// Runtime input engine bound to a single Android VM viewport.
#[derive(Debug, Clone)]
pub struct KeymapperEngine {
    profile: Option<KeymapProfile>,
    synth: MultiTouchSynthesizer,
    pointer_lock: PointerLockController,
    gamepad_mapper: GamepadMapper,
    pressed_keys: HashSet<String>,
    viewport_width: u32,
    viewport_height: u32,
    cursor_pos: NormalizedPoint,
    fps_camera_pos: Option<NormalizedPoint>,
}

impl Default for KeymapperEngine {
    fn default() -> Self {
        Self::new(1920, 1080)
    }
}

impl KeymapperEngine {
    /// Creates an idle [`KeymapperEngine`] sized for the given Android display dimensions.
    pub fn new(viewport_width: u32, viewport_height: u32) -> Self {
        Self {
            profile: None,
            synth: MultiTouchSynthesizer::new(),
            pointer_lock: PointerLockController::default(),
            gamepad_mapper: GamepadMapper::default(),
            pressed_keys: HashSet::new(),
            viewport_width: viewport_width.max(320),
            viewport_height: viewport_height.max(320),
            cursor_pos: NormalizedPoint::new(0.5, 0.5),
            fps_camera_pos: None,
        }
    }

    /// Updates target Android screen dimensions for `evdev` coordinate scaling.
    pub fn set_viewport_size(&mut self, width: u32, height: u32) {
        self.viewport_width = width.max(320);
        self.viewport_height = height.max(320);
    }

    /// Returns the currently loaded per-package profile, if any.
    pub const fn active_profile(&self) -> Option<&KeymapProfile> {
        self.profile.as_ref()
    }

    /// Returns the active Wayland FPS pointer-lock state.
    pub const fn pointer_lock_state(&self) -> PointerLockState {
        self.pointer_lock.state()
    }

    /// Returns the active [`GamepadMode`].
    pub const fn gamepad_mode(&self) -> GamepadMode {
        self.gamepad_mapper.mode
    }

    /// Returns the number of currently active virtual multi-touch fingers.
    pub fn active_touch_count(&self) -> usize {
        self.synth.active_count()
    }

    /// Replaces the active [`KeymapProfile`], releasing all stale fingers and unlocking FPS aim.
    pub fn load_profile(&mut self, profile: KeymapProfile) -> Vec<TouchPoint> {
        let released = self.release_all();
        self.configure_from_profile(&profile);
        self.profile = Some(profile);
        released
    }

    /// Clears the active profile and releases every active finger.
    pub fn clear_profile(&mut self) -> Vec<TouchPoint> {
        self.profile = None;
        self.release_all()
    }

    /// Automatically switches keymapper profiles when Android's foreground package changes.
    ///
    /// Returns `(released_points, loaded_profile_name)` so the caller can flush finger-up events
    /// and update the COSMIC HUD banner.
    pub fn on_foreground_package_changed(
        &mut self,
        package_name: &str,
        repo: &KeymapRepository,
    ) -> Result<(Vec<TouchPoint>, Option<String>), InputError> {
        if self
            .profile
            .as_ref()
            .is_some_and(|p| p.package_name == package_name)
        {
            return Ok((
                Vec::new(),
                self.profile.as_ref().map(|p| p.profile_name.clone()),
            ));
        }

        if let Some(found) = repo.load_profile_if_exists(package_name)? {
            let name = found.profile_name.clone();
            let released = self.load_profile(found);
            Ok((released, Some(name)))
        } else {
            let released = self.clear_profile();
            Ok((released, None))
        }
    }

    /// Updates the normalized desktop mouse cursor position (used by `MobaSkillShot` aiming).
    pub fn on_mouse_move_abs(&mut self, pos: NormalizedPoint) {
        self.cursor_pos = pos.clamped();
    }

    /// Manually toggles Wayland FPS pointer lock (`F1` button or UI toolbar toggle).
    pub fn toggle_pointer_lock(&mut self) -> (PointerLockState, Vec<TouchPoint>) {
        let next = self.pointer_lock.toggle();
        let mut pts = Vec::new();
        if next == PointerLockState::Unlocked {
            self.release_fps_fingers(&mut pts);
        }
        (next, pts)
    }

    /// Releases every active finger and unlocks FPS pointer lock (e.g. on focus loss).
    pub fn release_all(&mut self) -> Vec<TouchPoint> {
        self.pressed_keys.clear();
        self.pointer_lock.unlock();
        self.fps_camera_pos = None;
        self.synth.release_all()
    }

    /// Encodes a batch of [`TouchPoint`] updates into a Linux `evdev` Type B [`TouchFrame`].
    pub fn build_frame(&self, points: Vec<TouchPoint>) -> TouchFrame {
        self.synth
            .encode_evdev_frame(points, self.viewport_width, self.viewport_height)
    }

    /// Handles a host keyboard key press or release, returning synthesized multi-touch points.
    pub fn on_key_event(&mut self, key: &str, pressed: bool) -> Vec<TouchPoint> {
        let mut out = Vec::new();

        if pressed {
            if let Some(new_state) = self.pointer_lock.handle_key_press(key) {
                if new_state == PointerLockState::Unlocked {
                    self.release_fps_fingers(&mut out);
                }
                return out;
            }
            if !self.pressed_keys.insert(key.to_string()) {
                return out;
            }
        } else {
            self.pressed_keys.remove(key);
        }

        let Some(profile) = self.profile.clone() else {
            return out;
        };

        for binding in &profile.bindings {
            match binding {
                ControlBinding::DPad {
                    up,
                    down,
                    left,
                    right,
                    center,
                    radius,
                } => {
                    if matches_any(key, [up, down, left, right]) {
                        self.update_dpad(up, down, left, right, *center, *radius, &mut out);
                    }
                }
                ControlBinding::Tap {
                    key: bind_key,
                    position,
                    ..
                }
                | ControlBinding::RepeatTap {
                    key: bind_key,
                    position,
                    ..
                } => {
                    if bind_key.eq_ignore_ascii_case(key) {
                        self.apply_simple_key_touch(bind_key, *position, pressed, &mut out);
                    }
                }
                ControlBinding::Swipe {
                    key: bind_key,
                    from,
                    to,
                    ..
                } => {
                    if pressed && bind_key.eq_ignore_ascii_case(key) {
                        self.emit_swipe(bind_key, *from, *to, &mut out);
                    }
                }
                ControlBinding::MobaSkillShot {
                    key: bind_key,
                    center,
                    range_radius,
                    quick_cast,
                    ..
                } => {
                    if bind_key.eq_ignore_ascii_case(key) {
                        self.handle_moba_skillshot(
                            bind_key,
                            *center,
                            *range_radius,
                            *quick_cast,
                            pressed,
                            &mut out,
                        );
                    }
                }
                ControlBinding::Macro {
                    key: bind_key,
                    steps,
                    ..
                } => {
                    if pressed && bind_key.eq_ignore_ascii_case(key) {
                        self.emit_macro(bind_key, steps, &mut out);
                    }
                }
                ControlBinding::FpsAim { .. } => {}
            }
        }

        out
    }

    /// Handles a host mouse button press/release (drives `FpsAim::fire_button` when locked).
    pub fn on_mouse_button(&mut self, button: &str, pressed: bool) -> Vec<TouchPoint> {
        let mut out = Vec::new();
        if !self.pointer_lock.is_locked() {
            return out;
        }
        let Some(profile) = self.profile.as_ref() else {
            return out;
        };
        for binding in &profile.bindings {
            if let ControlBinding::FpsAim {
                fire_button,
                center,
                ..
            } = binding
                && fire_button.eq_ignore_ascii_case(button)
            {
                let fire_pos = NormalizedPoint::new((center.x + 0.22).min(0.95), center.y + 0.08);
                if pressed {
                    if let Some(pt) = self.synth.press(FingerOwner::FpsFire, fire_pos) {
                        out.push(pt);
                    }
                } else if let Some(pt) = self.synth.release(&FingerOwner::FpsFire) {
                    out.push(pt);
                }
            }
        }
        out
    }

    /// Handles relative Wayland mouse motion (`dx`, `dy` in logical pixels) while FPS lock is on.
    ///
    /// Automatically recenters the virtual camera drag finger whenever it nears screen edges
    /// so players can turn infinitely 360 degrees without hitting the Android viewport boundary.
    pub fn on_mouse_delta(&mut self, delta_x: f32, delta_y: f32) -> Vec<TouchPoint> {
        let mut out = Vec::new();
        let Some((nx, ny)) = self.pointer_lock.scale_relative_delta(
            delta_x,
            delta_y,
            self.viewport_width,
            self.viewport_height,
        ) else {
            return out;
        };
        let Some(center) = self.fps_aim_center() else {
            return out;
        };

        let current = if let Some(pos) = self.fps_camera_pos {
            pos
        } else {
            if let Some(down) = self.synth.press(FingerOwner::FpsCamera, center) {
                out.push(down);
            }
            self.fps_camera_pos = Some(center);
            center
        };

        let next_x = current.x + nx;
        let next_y = current.y + ny;

        if !(FPS_EDGE_MIN..=FPS_EDGE_MAX).contains(&next_x)
            || !(FPS_EDGE_MIN..=FPS_EDGE_MAX).contains(&next_y)
        {
            if let Some(up) = self.synth.release(&FingerOwner::FpsCamera) {
                out.push(up);
            }
            if let Some(down) = self.synth.press(FingerOwner::FpsCamera, center) {
                out.push(down);
            }
            let recentered = NormalizedPoint::new(center.x + nx, center.y + ny);
            if let Some(mv) = self.synth.move_to(FingerOwner::FpsCamera, recentered) {
                out.push(mv);
            }
            self.fps_camera_pos = Some(recentered);
        } else {
            let moved = NormalizedPoint::new(next_x, next_y);
            if let Some(mv) = self.synth.move_to(FingerOwner::FpsCamera, moved) {
                out.push(mv);
            }
            self.fps_camera_pos = Some(moved);
        }

        out
    }

    /// Handles a gamepad left-stick update (`-1.0..=1.0`).
    pub fn on_gamepad_left_stick(&mut self, x: f32, y: f32) -> Vec<TouchPoint> {
        self.gamepad_mapper
            .on_left_stick(x, y, &mut self.synth)
            .into_iter()
            .collect()
    }

    /// Handles a gamepad right-stick update (`-1.0..=1.0`).
    pub fn on_gamepad_right_stick(&mut self, x: f32, y: f32) -> Vec<TouchPoint> {
        self.gamepad_mapper
            .on_right_stick(x, y, &mut self.synth)
            .into_iter()
            .collect()
    }

    /// Handles a gamepad button press/release.
    pub fn on_gamepad_button(&mut self, button: GamepadButton, pressed: bool) -> Vec<TouchPoint> {
        self.gamepad_mapper
            .on_button(button, pressed, &mut self.synth)
            .into_iter()
            .collect()
    }

    fn configure_from_profile(&mut self, profile: &KeymapProfile) {
        self.gamepad_mapper.mode = profile.gamepad_mode;
        if !profile.gamepad_bindings.is_empty() {
            self.gamepad_mapper
                .bindings
                .clone_from(&profile.gamepad_bindings);
        }
        for binding in &profile.bindings {
            match binding {
                ControlBinding::DPad { center, radius, .. } => {
                    self.gamepad_mapper.left_stick_center = *center;
                    self.gamepad_mapper.left_stick_radius = *radius;
                }
                ControlBinding::FpsAim {
                    toggle_lock_key,
                    sensitivity_x,
                    sensitivity_y,
                    center,
                    ..
                } => {
                    self.pointer_lock = PointerLockController::new(
                        toggle_lock_key.clone(),
                        *sensitivity_x,
                        *sensitivity_y,
                    );
                    self.gamepad_mapper.right_stick_center = *center;
                }
                _ => {}
            }
        }
    }

    fn fps_aim_center(&self) -> Option<NormalizedPoint> {
        self.profile
            .as_ref()?
            .bindings
            .iter()
            .find_map(|b| match b {
                ControlBinding::FpsAim { center, .. } => Some(*center),
                _ => None,
            })
    }

    fn release_fps_fingers(&mut self, out: &mut Vec<TouchPoint>) {
        self.fps_camera_pos = None;
        if let Some(pt) = self.synth.release(&FingerOwner::FpsCamera) {
            out.push(pt);
        }
        if let Some(pt) = self.synth.release(&FingerOwner::FpsFire) {
            out.push(pt);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn update_dpad(
        &mut self,
        up: &str,
        down: &str,
        left: &str,
        right: &str,
        center: NormalizedPoint,
        radius: f32,
        out: &mut Vec<TouchPoint>,
    ) {
        let mut vx = 0.0_f32;
        let mut vy = 0.0_f32;
        if self.is_pressed(up) {
            vy -= 1.0;
        }
        if self.is_pressed(down) {
            vy += 1.0;
        }
        if self.is_pressed(left) {
            vx -= 1.0;
        }
        if self.is_pressed(right) {
            vx += 1.0;
        }

        if vx == 0.0 && vy == 0.0 {
            if let Some(pt) = self.synth.release(&FingerOwner::DPad) {
                out.push(pt);
            }
            return;
        }

        let len = vx.hypot(vy);
        let nx = vx / len;
        let ny = vy / len;
        let target = NormalizedPoint::new(center.x + nx * radius, center.y + ny * radius);
        if let Some(pt) = self.synth.move_to(FingerOwner::DPad, target) {
            out.push(pt);
        }
    }

    fn apply_simple_key_touch(
        &mut self,
        bind_key: &str,
        position: NormalizedPoint,
        pressed: bool,
        out: &mut Vec<TouchPoint>,
    ) {
        let owner = FingerOwner::Key(bind_key.to_string());
        if pressed {
            if let Some(pt) = self.synth.press(owner, position) {
                out.push(pt);
            }
        } else if let Some(pt) = self.synth.release(&owner) {
            out.push(pt);
        }
    }

    fn emit_swipe(
        &mut self,
        bind_key: &str,
        from: NormalizedPoint,
        to: NormalizedPoint,
        out: &mut Vec<TouchPoint>,
    ) {
        let owner = FingerOwner::Key(format!("swipe:{bind_key}"));
        let mid = NormalizedPoint::new(f32::midpoint(from.x, to.x), f32::midpoint(from.y, to.y));
        if let Some(p) = self.synth.press(owner.clone(), from) {
            out.push(p);
        }
        if let Some(p) = self.synth.move_to(owner.clone(), mid) {
            out.push(p);
        }
        if let Some(p) = self.synth.move_to(owner.clone(), to) {
            out.push(p);
        }
        if let Some(p) = self.synth.release(&owner) {
            out.push(p);
        }
    }

    fn handle_moba_skillshot(
        &mut self,
        bind_key: &str,
        center: NormalizedPoint,
        range_radius: f32,
        quick_cast: bool,
        pressed: bool,
        out: &mut Vec<TouchPoint>,
    ) {
        let owner = FingerOwner::MobaSkill(bind_key.to_string());
        let horiz = self.cursor_pos.x - 0.5;
        let vert = self.cursor_pos.y - 0.5;
        let mag = horiz.hypot(vert).max(0.001);
        let clamped_mag = mag.min(0.45) / 0.45;
        let aim_pos = NormalizedPoint::new(
            center.x + (horiz / mag) * range_radius * clamped_mag,
            center.y + (vert / mag) * range_radius * clamped_mag,
        );

        if pressed {
            if let Some(down) = self.synth.press(owner.clone(), center) {
                out.push(down);
            }
            if let Some(mv) = self.synth.move_to(owner.clone(), aim_pos) {
                out.push(mv);
            }
            if quick_cast && let Some(up) = self.synth.release(&owner) {
                out.push(up);
            }
        } else if !quick_cast && let Some(up) = self.synth.release(&owner) {
            out.push(up);
        }
    }

    fn emit_macro(&mut self, bind_key: &str, steps: &[MacroStep], out: &mut Vec<TouchPoint>) {
        for (idx, step) in steps.iter().enumerate() {
            match step {
                MacroStep::Tap { position, .. } => {
                    let owner = FingerOwner::Key(format!("macro:{bind_key}:{idx}"));
                    if let Some(down) = self.synth.press(owner.clone(), *position) {
                        out.push(down);
                    }
                    if let Some(up) = self.synth.release(&owner) {
                        out.push(up);
                    }
                }
                MacroStep::Swipe { from, to, .. } => {
                    self.emit_swipe(&format!("macro:{bind_key}:{idx}"), *from, *to, out);
                }
                MacroStep::Wait { .. } => {}
            }
        }
    }

    fn is_pressed(&self, key: &str) -> bool {
        self.pressed_keys
            .iter()
            .any(|k| k.eq_ignore_ascii_case(key))
    }
}

fn matches_any(key: &str, candidates: [&String; 4]) -> bool {
    candidates.iter().any(|c| c.eq_ignore_ascii_case(key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::multitouch::TouchAction;
    use cosmodroid_core::CosmoDroidPaths;
    use uuid::Uuid;

    #[test]
    fn simultaneous_wasd_diagonal_fps_aim_fire_and_jump_never_collide() {
        let mut engine = KeymapperEngine::new(1920, 1080);
        engine.load_profile(KeymapProfile::fps_template("com.example.fps"));

        // Diagonal W + D movement normalizes vector to 1/sqrt(2)
        let w_pts = engine.on_key_event("KeyW", true);
        let d_pts = engine.on_key_event("KeyD", true);
        assert_eq!(w_pts.len(), 1);
        assert_eq!(d_pts.len(), 1);
        let dpad_pos = d_pts[0].position;
        let expected_dx = 0.10 * std::f32::consts::FRAC_1_SQRT_2;
        assert!((dpad_pos.x - (0.16 + expected_dx)).abs() < 1e-4);
        assert!((dpad_pos.y - (0.75 - expected_dx)).abs() < 1e-4);

        // Toggle FPS pointer lock with F1, aim mouse, fire, and jump simultaneously
        let _ = engine.on_key_event("F1", true);
        assert_eq!(engine.pointer_lock_state(), PointerLockState::Locked);

        let aim_pts = engine.on_mouse_delta(96.0, 0.0);
        let fire_pts = engine.on_mouse_button("MouseLeft", true);
        let jump_pts = engine.on_key_event("Space", true);

        let slots = [
            d_pts[0].slot,
            aim_pts[0].slot,
            fire_pts[0].slot,
            jump_pts[0].slot,
        ];
        let unique: HashSet<u8> = slots.into_iter().collect();
        assert_eq!(unique.len(), 4);
        assert_eq!(engine.active_touch_count(), 4);
    }

    #[test]
    fn fps_camera_recenters_cleanly_on_360_degree_turn_edge() {
        let mut engine = KeymapperEngine::new(1000, 1000);
        engine.load_profile(KeymapProfile::fps_template("com.example.fps"));
        let _ = engine.on_key_event("F1", true);

        // Push camera near right edge (> 0.92 from center 0.65)
        let _ = engine.on_mouse_delta(200.0, 0.0);
        let edge_pts = engine.on_mouse_delta(150.0, 0.0);

        assert!(edge_pts.iter().any(|p| p.action == TouchAction::Up));
        assert!(edge_pts.iter().any(|p| p.action == TouchAction::Down));
        assert!(edge_pts.iter().any(|p| p.action == TouchAction::Move));
    }

    #[test]
    fn moba_skillshot_and_auto_profile_switch_work_cleanly() {
        let root = std::env::temp_dir().join(format!("cd-eng-{}", Uuid::new_v4()));
        let paths = CosmoDroidPaths::under_root(&root);
        paths.ensure_all().unwrap();
        let repo = KeymapRepository::new(paths);

        repo.save_profile(&KeymapProfile::moba_template("com.example.moba"))
            .unwrap();

        let mut engine = KeymapperEngine::new(1920, 1080);
        let (_, loaded) = engine
            .on_foreground_package_changed("com.example.moba", &repo)
            .unwrap();
        assert!(loaded.is_some());

        engine.on_mouse_move_abs(NormalizedPoint::new(0.9, 0.5));
        let skill_pts = engine.on_key_event("KeyQ", true);
        assert!(skill_pts.len() >= 2);
        assert!(skill_pts[1].position.x > skill_pts[0].position.x);

        // Switching to an unmapped app clears profile and releases held fingers
        let (released, next) = engine
            .on_foreground_package_changed("com.android.launcher3", &repo)
            .unwrap();
        assert!(next.is_none());
        let _ = released;
        assert_eq!(engine.active_touch_count(), 0);

        let _ = std::fs::remove_dir_all(&root);
    }
}
