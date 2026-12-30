//! Visual Macro Recorder & Loop Scheduler for `CosmoDroid` Pro Gaming Pack.
//!
//! Records live normalized taps and swipes with inter-action wait delays, packages them
//! into a standard [`ControlBinding::Macro`] persisted inside `.ron` keymap profiles,
//! and expands multi-iteration loop playback schedules for gacha / idle / combo workflows.

use std::time::Instant;

use crate::{ControlBinding, MacroStep, NormalizedPoint};

const MAX_RECORDED_WAIT_MS: u32 = 15_000;
const MIN_RECORDED_WAIT_MS: u32 = 35;

/// Stateful live visual macro recorder capturing user viewport gestures.
#[derive(Debug, Clone, Default)]
pub struct MacroRecorder {
    recording: bool,
    started_at: Option<Instant>,
    last_event_at: Option<Instant>,
    steps: Vec<MacroStep>,
}

impl MacroRecorder {
    /// Starts a fresh recording session, clearing any previously buffered steps.
    pub fn start(&mut self) {
        let now = Instant::now();
        self.recording = true;
        self.started_at = Some(now);
        self.last_event_at = Some(now);
        self.steps.clear();
    }

    /// Stops recording while retaining the captured steps for preview or saving.
    pub fn stop(&mut self) {
        self.recording = false;
    }

    /// Clears all recorded steps and resets recording state.
    pub fn clear(&mut self) {
        self.recording = false;
        self.started_at = None;
        self.last_event_at = None;
        self.steps.clear();
    }

    /// Returns whether the recorder is actively capturing viewport input.
    #[must_use]
    pub const fn is_recording(&self) -> bool {
        self.recording
    }

    /// Returns the captured [`MacroStep`] sequence.
    #[must_use]
    pub fn steps(&self) -> &[MacroStep] {
        &self.steps
    }

    /// Records a tap at normalized viewport coordinates using real elapsed wall-clock timing.
    pub fn record_tap(&mut self, position: NormalizedPoint, hold_ms: u32) {
        self.record_tap_at(position, hold_ms, Instant::now());
    }

    /// Deterministic timestamp variant of [`Self::record_tap`] for testing.
    pub fn record_tap_at(&mut self, position: NormalizedPoint, hold_ms: u32, now: Instant) {
        if !self.recording {
            return;
        }
        self.push_elapsed_wait(now);
        self.steps.push(MacroStep::Tap {
            position: position.clamped(),
            hold_ms: hold_ms.clamp(20, 3_000),
        });
        self.last_event_at = Some(now);
    }

    /// Records a drag/swipe gesture between two normalized viewport points.
    pub fn record_swipe(&mut self, from: NormalizedPoint, to: NormalizedPoint, duration_ms: u32) {
        self.record_swipe_at(from, to, duration_ms, Instant::now());
    }

    /// Deterministic timestamp variant of [`Self::record_swipe`] for testing.
    pub fn record_swipe_at(
        &mut self,
        from: NormalizedPoint,
        to: NormalizedPoint,
        duration_ms: u32,
        now: Instant,
    ) {
        if !self.recording {
            return;
        }
        self.push_elapsed_wait(now);
        self.steps.push(MacroStep::Swipe {
            from: from.clamped(),
            to: to.clamped(),
            duration_ms: duration_ms.clamp(40, 3_000),
        });
        self.last_event_at = Some(now);
    }

    /// Appends an explicit fixed wait step (useful for idle/gacha cooldown timers).
    pub fn push_wait(&mut self, duration_ms: u32) {
        if duration_ms > 0 {
            self.steps.push(MacroStep::Wait {
                duration_ms: duration_ms.min(60_000),
            });
        }
    }

    /// Converts the captured steps into a persistable [`ControlBinding::Macro`].
    #[must_use]
    pub fn build_binding(
        &self,
        hotkey: impl Into<String>,
        label: impl Into<String>,
    ) -> Option<ControlBinding> {
        if self.steps.is_empty() {
            return None;
        }
        let label_str = label.into();
        Some(ControlBinding::Macro {
            key: hotkey.into(),
            label: if label_str.trim().is_empty() {
                Some("Özel Makro".into())
            } else {
                Some(label_str)
            },
            steps: self.steps.clone(),
        })
    }

    fn push_elapsed_wait(&mut self, now: Instant) {
        if self.steps.is_empty() {
            return;
        }
        if let Some(prev) = self.last_event_at {
            let delta = u32::try_from(now.saturating_duration_since(prev).as_millis())
                .unwrap_or(MAX_RECORDED_WAIT_MS);
            if delta >= MIN_RECORDED_WAIT_MS {
                self.steps.push(MacroStep::Wait {
                    duration_ms: delta.min(MAX_RECORDED_WAIT_MS),
                });
            }
        }
    }
}

/// Expands a [`MacroStep`] sequence for `repeat_count` iterations (`1..=50`) with a brief
/// `inter_loop_delay_ms` pause between loops.
#[must_use]
pub fn expand_macro_loop(
    steps: &[MacroStep],
    repeat_count: u8,
    inter_loop_delay_ms: u32,
) -> Vec<MacroStep> {
    if steps.is_empty() {
        return Vec::new();
    }
    let loops = usize::from(repeat_count.clamp(1, 50));
    let mut expanded = Vec::with_capacity(steps.len() * loops + loops);
    for i in 0..loops {
        expanded.extend(steps.iter().cloned());
        if i + 1 < loops && inter_loop_delay_ms > 0 {
            expanded.push(MacroStep::Wait {
                duration_ms: inter_loop_delay_ms.min(60_000),
            });
        }
    }
    expanded
}

/// Summarizes a [`MacroStep`] in concise Turkish for the COSMIC Macro Editor.
#[must_use]
pub fn format_macro_step(step: &MacroStep) -> String {
    match step {
        MacroStep::Tap { position, hold_ms } => {
            format!(
                "Dokun ({:.2}, {:.2}) • {hold_ms} ms",
                position.x, position.y
            )
        }
        MacroStep::Swipe {
            from,
            to,
            duration_ms,
        } => format!(
            "Kaydır ({:.2},{:.2}) → ({:.2},{:.2}) • {duration_ms} ms",
            from.x, from.y, to.x, to.y
        ),
        MacroStep::Wait { duration_ms } => format!("Bekle {duration_ms} ms"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn records_timed_taps_and_swipes_and_expands_loops() {
        let mut rec = MacroRecorder::default();
        rec.start();
        let t0 = Instant::now();
        rec.record_tap_at(NormalizedPoint::new(0.5, 0.5), 60, t0);
        rec.record_swipe_at(
            NormalizedPoint::new(0.2, 0.7),
            NormalizedPoint::new(0.8, 0.3),
            140,
            t0 + Duration::from_millis(250),
        );
        rec.stop();

        assert_eq!(rec.steps().len(), 3);
        assert!(matches!(
            rec.steps()[1],
            MacroStep::Wait { duration_ms: 250 }
        ));

        let binding = rec.build_binding("KeyM", "Auto Farm").unwrap();
        let ControlBinding::Macro { key, steps, .. } = binding else {
            panic!("expected Macro binding");
        };
        assert_eq!(key, "KeyM");

        let looped = expand_macro_loop(&steps, 3, 500);
        assert_eq!(looped.len(), 3 * 3 + 2);
    }
}
