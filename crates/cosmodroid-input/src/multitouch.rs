//! Deterministic 10-slot multi-touch synthesizer (`0..=9`) with Linux `evdev` Multi-Touch
//! Protocol Type B event generation.
//!
//! Ensures simultaneous WASD movement, FPS mouse camera drag, fire button, and skill taps
//! never collide on the same Android pointer slot.

use serde::{Deserialize, Serialize};

use crate::NormalizedPoint;

/// Maximum simultaneous virtual fingers supported by Android's `InputReader`.
pub const MAX_TOUCH_SLOTS: usize = 10;

/// Linux `evdev` event type constants (`linux/input-event-codes.h`).
pub mod evdev_codes {
    pub const EV_SYN: u16 = 0x00;
    pub const EV_KEY: u16 = 0x01;
    pub const EV_ABS: u16 = 0x03;

    pub const SYN_REPORT: u16 = 0x00;
    pub const BTN_TOUCH: u16 = 0x14a;

    pub const ABS_MT_SLOT: u16 = 0x2f;
    pub const ABS_MT_POSITION_X: u16 = 0x35;
    pub const ABS_MT_POSITION_Y: u16 = 0x36;
    pub const ABS_MT_TRACKING_ID: u16 = 0x39;
}

/// Logical owner holding a virtual multi-touch finger slot.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FingerOwner {
    /// Virtual WASD / Left-Stick movement joystick.
    DPad,
    /// Wayland FPS camera look drag finger.
    FpsCamera,
    /// Primary fire touch while in FPS pointer-lock mode.
    FpsFire,
    /// Keyboard key or tap binding (e.g. `"Space"`, `"KeyR"`).
    Key(String),
    /// MOBA directional skillshot drag finger.
    MobaSkill(String),
    /// Gamepad virtual button or stick owner.
    Gamepad(String),
}

/// Lifecycle phase of a virtual finger contact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TouchAction {
    Down,
    Move,
    Up,
}

/// Single synthesized touch event ready for forwarding to Android `virtio-input` or `guest-agent`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TouchPoint {
    pub slot: u8,
    pub tracking_id: i32,
    pub position: NormalizedPoint,
    pub action: TouchAction,
}

/// Portable representation of a Linux `input_event` tuple (`type`, `code`, `value`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvdevEvent {
    pub event_type: u16,
    pub code: u16,
    pub value: i32,
}

/// Bundled touch points and their corresponding Linux Multi-Touch Protocol Type B `evdev` frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TouchFrame {
    pub points: Vec<TouchPoint>,
    pub evdev_events: Vec<EvdevEvent>,
}

#[derive(Debug, Clone)]
struct ActiveFinger {
    owner: FingerOwner,
    tracking_id: i32,
    position: NormalizedPoint,
}

/// Tracks up to 10 simultaneous virtual touch fingers and allocates collision-free slots.
#[derive(Debug, Clone)]
pub struct MultiTouchSynthesizer {
    slots: [Option<ActiveFinger>; MAX_TOUCH_SLOTS],
    next_tracking_id: i32,
}

impl Default for MultiTouchSynthesizer {
    fn default() -> Self {
        Self::new()
    }
}

impl MultiTouchSynthesizer {
    /// Creates an empty 10-slot multi-touch synthesizer.
    pub fn new() -> Self {
        Self {
            slots: std::array::from_fn(|_| None),
            next_tracking_id: 1,
        }
    }

    /// Returns the number of fingers currently touching the virtual screen.
    pub fn active_count(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }

    /// Looks up the active slot index (`0..=9`) currently assigned to `owner`.
    pub fn slot_for(&self, owner: &FingerOwner) -> Option<u8> {
        self.slots.iter().enumerate().find_map(|(idx, entry)| {
            entry
                .as_ref()
                .filter(|f| &f.owner == owner)
                .and_then(|_| u8::try_from(idx).ok())
        })
    }

    /// Returns the current normalized position of an active finger owned by `owner`.
    pub fn position_of(&self, owner: &FingerOwner) -> Option<NormalizedPoint> {
        self.slots
            .iter()
            .flatten()
            .find(|f| &f.owner == owner)
            .map(|f| f.position)
    }

    /// Touches down a virtual finger for `owner` at `position`.
    ///
    /// If `owner` already holds a slot, updates its position as a [`TouchAction::Move`].
    /// Returns `None` only when all 10 slots are already occupied by other owners.
    pub fn press(&mut self, owner: FingerOwner, position: NormalizedPoint) -> Option<TouchPoint> {
        let pos = position.clamped();
        if let Some(existing_idx) = self.find_slot_index(&owner) {
            let finger = self.slots[existing_idx].as_mut()?;
            finger.position = pos;
            return Some(TouchPoint {
                slot: u8::try_from(existing_idx).ok()?,
                tracking_id: finger.tracking_id,
                position: pos,
                action: TouchAction::Move,
            });
        }

        let free_idx = self.slots.iter().position(Option::is_none)?;
        let tracking_id = self.allocate_tracking_id();
        self.slots[free_idx] = Some(ActiveFinger {
            owner,
            tracking_id,
            position: pos,
        });

        Some(TouchPoint {
            slot: u8::try_from(free_idx).ok()?,
            tracking_id,
            position: pos,
            action: TouchAction::Down,
        })
    }

    /// Moves an existing finger held by `owner` to `position`.
    ///
    /// If `owner` is not yet touching, falls back to pressing down cleanly.
    pub fn move_to(&mut self, owner: FingerOwner, position: NormalizedPoint) -> Option<TouchPoint> {
        let pos = position.clamped();
        if let Some(idx) = self.find_slot_index(&owner) {
            let finger = self.slots[idx].as_mut()?;
            finger.position = pos;
            Some(TouchPoint {
                slot: u8::try_from(idx).ok()?,
                tracking_id: finger.tracking_id,
                position: pos,
                action: TouchAction::Move,
            })
        } else {
            self.press(owner, pos)
        }
    }

    /// Lifts the virtual finger held by `owner`, freeing its slot for reuse.
    pub fn release(&mut self, owner: &FingerOwner) -> Option<TouchPoint> {
        let idx = self.find_slot_index(owner)?;
        let finger = self.slots[idx].take()?;
        Some(TouchPoint {
            slot: u8::try_from(idx).ok()?,
            tracking_id: finger.tracking_id,
            position: finger.position,
            action: TouchAction::Up,
        })
    }

    /// Releases every currently active virtual finger (used on focus loss, profile switch, or panic unlock).
    pub fn release_all(&mut self) -> Vec<TouchPoint> {
        let mut released = Vec::new();
        for (idx, slot) in self.slots.iter_mut().enumerate() {
            if let Some(finger) = slot.take()
                && let Ok(slot_u8) = u8::try_from(idx)
            {
                released.push(TouchPoint {
                    slot: slot_u8,
                    tracking_id: finger.tracking_id,
                    position: finger.position,
                    action: TouchAction::Up,
                });
            }
        }
        released
    }

    /// Converts a batch of [`TouchPoint`] updates into a Linux Multi-Touch Protocol Type B [`TouchFrame`].
    pub fn encode_evdev_frame(
        &self,
        points: Vec<TouchPoint>,
        screen_width: u32,
        screen_height: u32,
    ) -> TouchFrame {
        use evdev_codes::{
            ABS_MT_POSITION_X, ABS_MT_POSITION_Y, ABS_MT_SLOT, ABS_MT_TRACKING_ID, BTN_TOUCH,
            EV_ABS, EV_KEY, EV_SYN, SYN_REPORT,
        };

        let mut events = Vec::with_capacity(points.len() * 4 + 2);
        let mut saw_down = false;

        for pt in &points {
            let (px, py) = pt.position.to_pixels(screen_width, screen_height);
            let pos_x = i32::try_from(px).unwrap_or(i32::MAX);
            let pos_y = i32::try_from(py).unwrap_or(i32::MAX);

            events.push(EvdevEvent {
                event_type: EV_ABS,
                code: ABS_MT_SLOT,
                value: i32::from(pt.slot),
            });

            match pt.action {
                TouchAction::Down => {
                    saw_down = true;
                    events.push(EvdevEvent {
                        event_type: EV_ABS,
                        code: ABS_MT_TRACKING_ID,
                        value: pt.tracking_id,
                    });
                    events.push(EvdevEvent {
                        event_type: EV_ABS,
                        code: ABS_MT_POSITION_X,
                        value: pos_x,
                    });
                    events.push(EvdevEvent {
                        event_type: EV_ABS,
                        code: ABS_MT_POSITION_Y,
                        value: pos_y,
                    });
                }
                TouchAction::Move => {
                    events.push(EvdevEvent {
                        event_type: EV_ABS,
                        code: ABS_MT_POSITION_X,
                        value: pos_x,
                    });
                    events.push(EvdevEvent {
                        event_type: EV_ABS,
                        code: ABS_MT_POSITION_Y,
                        value: pos_y,
                    });
                }
                TouchAction::Up => {
                    events.push(EvdevEvent {
                        event_type: EV_ABS,
                        code: ABS_MT_TRACKING_ID,
                        value: -1,
                    });
                }
            }
        }

        if !points.is_empty() {
            if saw_down {
                events.push(EvdevEvent {
                    event_type: EV_KEY,
                    code: BTN_TOUCH,
                    value: 1,
                });
            } else if self.active_count() == 0 {
                events.push(EvdevEvent {
                    event_type: EV_KEY,
                    code: BTN_TOUCH,
                    value: 0,
                });
            }

            events.push(EvdevEvent {
                event_type: EV_SYN,
                code: SYN_REPORT,
                value: 0,
            });
        }

        TouchFrame {
            points,
            evdev_events: events,
        }
    }

    fn find_slot_index(&self, owner: &FingerOwner) -> Option<usize> {
        self.slots
            .iter()
            .position(|entry| entry.as_ref().is_some_and(|f| &f.owner == owner))
    }

    fn allocate_tracking_id(&mut self) -> i32 {
        let id = self.next_tracking_id;
        self.next_tracking_id = self.next_tracking_id.wrapping_add(1).max(1);
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allocates_10_collision_free_slots_and_reuses_released_slots() {
        let mut synth = MultiTouchSynthesizer::new();
        let mut used_slots = Vec::new();

        for i in 0..MAX_TOUCH_SLOTS {
            let pt = synth
                .press(
                    FingerOwner::Key(format!("K{i}")),
                    NormalizedPoint::new(0.1, 0.2),
                )
                .unwrap();
            assert_eq!(pt.action, TouchAction::Down);
            used_slots.push(pt.slot);
        }

        assert_eq!(synth.active_count(), MAX_TOUCH_SLOTS);
        used_slots.sort_unstable();
        used_slots.dedup();
        assert_eq!(used_slots.len(), MAX_TOUCH_SLOTS);

        // 11th simultaneous finger is gracefully rejected
        assert!(
            synth
                .press(FingerOwner::DPad, NormalizedPoint::new(0.5, 0.5))
                .is_none()
        );

        // Releasing slot 3 lets DPad reuse slot 3 immediately
        let up = synth.release(&FingerOwner::Key("K3".into())).unwrap();
        assert_eq!(up.slot, 3);
        assert_eq!(up.action, TouchAction::Up);

        let dpad = synth
            .press(FingerOwner::DPad, NormalizedPoint::new(0.16, 0.75))
            .unwrap();
        assert_eq!(dpad.slot, 3);
    }

    #[test]
    fn encodes_type_b_evdev_sequence_with_btn_touch_and_syn_report() {
        let mut synth = MultiTouchSynthesizer::new();
        let down = synth
            .press(FingerOwner::DPad, NormalizedPoint::new(0.5, 0.5))
            .unwrap();
        let frame_down = synth.encode_evdev_frame(vec![down], 1920, 1080);

        assert!(frame_down.evdev_events.iter().any(|e| {
            e.event_type == evdev_codes::EV_KEY && e.code == evdev_codes::BTN_TOUCH && e.value == 1
        }));
        assert_eq!(
            frame_down.evdev_events.last().unwrap().code,
            evdev_codes::SYN_REPORT
        );

        let up = synth.release(&FingerOwner::DPad).unwrap();
        let frame_up = synth.encode_evdev_frame(vec![up], 1920, 1080);
        assert!(frame_up.evdev_events.iter().any(|e| {
            e.event_type == evdev_codes::EV_ABS
                && e.code == evdev_codes::ABS_MT_TRACKING_ID
                && e.value == -1
        }));
        assert!(frame_up.evdev_events.iter().any(|e| {
            e.event_type == evdev_codes::EV_KEY && e.code == evdev_codes::BTN_TOUCH && e.value == 0
        }));
    }
}
