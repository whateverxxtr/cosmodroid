//! Multi-instance Eco-Mode, input synchronization, virtual sensor simulation,
//! snapshot metadata, auto-arrange layouts, and host RAM budget evaluation models.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Strategy applied when an Android VM instance enters Eco-Mode (unfocused or manually enabled).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EcoModePolicy {
    /// Lower guest refresh/FPS cap (5–30 FPS) and optionally mute audio while keeping VM alive.
    ThrottleFps,
    /// Suspend VM vCPUs (`QMP stop` / `crosvm suspend`) for maximum CPU and battery savings.
    PauseVm,
}

impl EcoModePolicy {
    /// Parses a CLI/IPC policy string (`throttle_fps` / `throttle` / `pause_vm` / `pause`).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "throttle" | "throttle_fps" | "fps" => Some(Self::ThrottleFps),
            "pause" | "pause_vm" | "freeze" | "suspend" => Some(Self::PauseVm),
            _ => None,
        }
    }

    /// Canonical `snake_case` identifier.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ThrottleFps => "throttle_fps",
            Self::PauseVm => "pause_vm",
        }
    }
}

/// Per-instance Eco-Mode configuration controlling background CPU/GPU/audio throttling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EcoModeConfig {
    /// Whether Eco-Mode is currently active for this instance.
    pub enabled: bool,
    /// Target background FPS cap (`5..=30`, default `10`) when using [`EcoModePolicy::ThrottleFps`].
    pub target_fps: u32,
    /// Whether guest audio should be muted while Eco-Mode is active.
    pub mute_audio: bool,
    /// Active Eco-Mode throttling strategy.
    pub policy: EcoModePolicy,
}

impl Default for EcoModeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            target_fps: 10,
            mute_audio: true,
            policy: EcoModePolicy::ThrottleFps,
        }
    }
}

impl EcoModeConfig {
    /// Returns a clamped copy guaranteeing `target_fps` stays within `5..=30`.
    #[must_use]
    pub const fn normalized(mut self) -> Self {
        if self.target_fps < 5 {
            self.target_fps = 5;
        } else if self.target_fps > 30 {
            self.target_fps = 30;
        }
        self
    }
}

/// Fixed-point geographic coordinate (`microdegrees` + integer meters) preserving `Eq` on configs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeoLocation {
    /// Latitude scaled by `1_000_000` (`-90_000_000..=90_000_000`).
    pub latitude_e6: i32,
    /// Longitude scaled by `1_000_000` (`-180_000_000..=180_000_000`).
    pub longitude_e6: i32,
    /// Altitude above sea level in meters.
    pub altitude_m: i32,
}

impl GeoLocation {
    /// Constructs a [`GeoLocation`] from floating-point degrees, clamping to valid WGS-84 bounds.
    #[allow(clippy::cast_possible_truncation)]
    pub fn from_degrees(latitude: f64, longitude: f64, altitude_m: f64) -> Self {
        let lat = latitude.clamp(-90.0, 90.0);
        let lon = longitude.clamp(-180.0, 180.0);
        let alt = altitude_m.clamp(-1_000.0, 100_000.0);
        Self {
            latitude_e6: (lat * 1_000_000.0).round() as i32,
            longitude_e6: (lon * 1_000_000.0).round() as i32,
            altitude_m: alt.round() as i32,
        }
    }

    /// Latitude in WGS-84 degrees.
    pub fn latitude_deg(self) -> f64 {
        f64::from(self.latitude_e6) / 1_000_000.0
    }

    /// Longitude in WGS-84 degrees.
    pub fn longitude_deg(self) -> f64 {
        f64::from(self.longitude_e6) / 1_000_000.0
    }

    /// Altitude in meters as `f64`.
    pub fn altitude_f64(self) -> f64 {
        f64::from(self.altitude_m)
    }

    /// Built-in named GPS presets for quick location spoofing in CLI and UI.
    pub fn built_in_presets() -> Vec<(&'static str, Self)> {
        vec![
            ("istanbul", Self::from_degrees(41.0082, 28.9784, 40.0)),
            ("tokyo", Self::from_degrees(35.6762, 139.6503, 40.0)),
            ("new_york", Self::from_degrees(40.7128, -74.0060, 10.0)),
            ("london", Self::from_degrees(51.5072, -0.1276, 11.0)),
            (
                "san_francisco",
                Self::from_degrees(37.7749, -122.4194, 16.0),
            ),
        ]
    }

    /// Looks up a built-in city preset by case-insensitive slug.
    pub fn preset_by_name(name: &str) -> Option<Self> {
        let needle = name.trim().to_ascii_lowercase().replace([' ', '-'], "_");
        Self::built_in_presets()
            .into_iter()
            .find(|(slug, _)| *slug == needle)
            .map(|(_, loc)| loc)
    }
}

/// Per-instance virtual sensor & environment simulation state (GPS, battery, airplane mode).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SensorSimulationConfig {
    /// Optional spoofed GPS coordinate injected into Android location provider.
    pub location: Option<GeoLocation>,
    /// Simulated battery charge percentage (`0..=100`).
    pub battery_percent: u8,
    /// Whether the virtual charger is connected.
    pub battery_charging: bool,
    /// Whether guest airplane mode / network offline simulation is enabled.
    pub airplane_mode: bool,
}

impl Default for SensorSimulationConfig {
    fn default() -> Self {
        Self {
            location: None,
            battery_percent: 100,
            battery_charging: true,
            airplane_mode: false,
        }
    }
}

/// Active Multi-Instance Sync session mirroring input from one leader VM to selected followers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncSessionConfig {
    /// Whether input mirroring is currently enabled.
    pub active: bool,
    /// Leader VM whose keyboard, mouse, and touch inputs are mirrored.
    pub leader_id: Uuid,
    /// Follower VMs receiving proportionally scaled touch & key events.
    pub follower_ids: Vec<Uuid>,
    /// Maximum randomized human-like delay in milliseconds (`0..=250`) applied per follower.
    pub jitter_ms: u32,
    /// Whether Android key events (`HOME`/`BACK`/keyboard) are mirrored.
    pub mirror_keyboard: bool,
    /// Whether multi-touch events are mirrored (scaled across differing display resolutions).
    pub mirror_touch: bool,
    /// Foreground Android package names excluded from mirroring.
    #[serde(default)]
    pub excluded_packages: Vec<String>,
}

impl SyncSessionConfig {
    /// Computes a deterministic bounded jitter delay (`0..=jitter_ms`) for a follower & step
    /// using a lightweight splitmix64 mixer (zero external RNG state needed).
    pub fn jitter_delay_ms(&self, follower_id: Uuid, sequence: u64) -> u64 {
        if self.jitter_ms == 0 {
            return 0;
        }
        let (hi, lo) = follower_id.as_u64_pair();
        let mut x = lo ^ hi.rotate_left(17) ^ sequence.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        x ^= x >> 31;
        let bound = u64::from(self.jitter_ms) + 1;
        x % bound
    }
}

/// Scales a pixel touch coordinate from a leader display resolution to a follower resolution
/// so Multi-Instance Sync remains accurate across mixed `1080p` / `720p` / portrait instances.
pub fn scale_touch_coordinate(coord_px: u32, source_extent: u32, target_extent: u32) -> u32 {
    if source_extent == 0 || target_extent == 0 {
        return coord_px;
    }
    let clamped = u64::from(coord_px.min(source_extent.saturating_sub(1)));
    let scaled = (clamped * u64::from(target_extent)) / u64::from(source_extent);
    u32::try_from(scaled)
        .unwrap_or(target_extent.saturating_sub(1))
        .min(target_extent.saturating_sub(1))
}

/// Auto-arrange tiling layouts compatible with COSMIC desktop multi-instance workflows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstanceLayoutPreset {
    Grid2x2,
    Grid3x2,
    MainAndSide,
    Cascade,
}

impl InstanceLayoutPreset {
    /// Parses a CLI/UI layout preset name.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "2x2" | "grid_2x2" | "grid2x2" => Some(Self::Grid2x2),
            "3x2" | "grid_3x2" | "grid3x2" => Some(Self::Grid3x2),
            "main_and_side" | "main_side" | "master" => Some(Self::MainAndSide),
            "cascade" | "stack" => Some(Self::Cascade),
            _ => None,
        }
    }

    /// Computes `(x, y, width, height)` window rectangles for `count` instances on a host display.
    pub fn compute_window_rects(
        self,
        count: usize,
        screen_width: u32,
        screen_height: u32,
    ) -> Vec<(u32, u32, u32, u32)> {
        if count == 0 || screen_width == 0 || screen_height == 0 {
            return Vec::new();
        }
        match self {
            Self::Grid2x2 => grid_rects(count, 2, 2, screen_width, screen_height),
            Self::Grid3x2 => grid_rects(count, 3, 2, screen_width, screen_height),
            Self::MainAndSide => {
                let main_w = (screen_width * 2) / 3;
                let side_w = screen_width.saturating_sub(main_w);
                let mut rects = vec![(0, 0, main_w, screen_height)];
                let side_count = count.saturating_sub(1);
                if side_count > 0 {
                    let side_count_u32 = u32::try_from(side_count).unwrap_or(1).max(1);
                    let cell_h = (screen_height / side_count_u32).max(1);
                    for idx in 0..side_count {
                        let idx_u32 = u32::try_from(idx).unwrap_or(0);
                        rects.push((main_w, idx_u32 * cell_h, side_w, cell_h));
                    }
                }
                rects
            }
            Self::Cascade => {
                let win_w = (screen_width * 3) / 5;
                let win_h = (screen_height * 3) / 5;
                let step = 42u32;
                (0..count)
                    .map(|idx| {
                        let offset = u32::try_from(idx).unwrap_or(0).saturating_mul(step);
                        let x = offset.min(screen_width.saturating_sub(win_w));
                        let y = offset.min(screen_height.saturating_sub(win_h));
                        (x, y, win_w, win_h)
                    })
                    .collect()
            }
        }
    }
}

fn grid_rects(
    count: usize,
    cols: u32,
    rows: u32,
    screen_width: u32,
    screen_height: u32,
) -> Vec<(u32, u32, u32, u32)> {
    let cell_w = (screen_width / cols.max(1)).max(1);
    let cell_h = (screen_height / rows.max(1)).max(1);
    let max_slots = cols.saturating_mul(rows).max(1);
    (0..count)
        .map(|idx| {
            let slot = u32::try_from(idx).unwrap_or(0) % max_slots;
            let col = slot % cols;
            let row = slot / cols;
            (col * cell_w, row * cell_h, cell_w, cell_h)
        })
        .collect()
}

/// Persistent metadata for a named `userdata` snapshot of an Android VM instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceSnapshotInfo {
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub size_bytes: u64,
    pub description: String,
}

/// Host memory/CPU budget summary used by the Multi-Instance OOM Guard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceBudgetReport {
    pub host_total_ram_mib: u64,
    pub allocated_ram_mib: u64,
    pub active_rss_mib: u64,
    pub running_instances: usize,
    pub utilization_percent: u8,
    pub warn_threshold_percent: u8,
    pub over_budget: bool,
    pub recommend_eco_mode: bool,
}

/// Evaluates whether running and starting VMs are approaching host memory exhaustion.
pub fn evaluate_resource_budget(
    host_total_ram_mib: u64,
    allocated_ram_mib: u64,
    active_rss_mib: u64,
    running_instances: usize,
    warn_threshold_percent: u8,
) -> ResourceBudgetReport {
    let threshold = warn_threshold_percent.clamp(50, 95);
    let effective_mib = allocated_ram_mib.max(active_rss_mib);
    let pct_u64 = host_total_ram_mib
        .checked_div(100)
        .filter(|&d| d > 0)
        .map_or(0, |one_pct| effective_mib / one_pct)
        .min(100);
    let utilization_percent = u8::try_from(pct_u64).unwrap_or(100);
    let over_budget = host_total_ram_mib > 0 && utilization_percent >= threshold;
    let recommend_eco_mode = over_budget || running_instances >= 2;
    ResourceBudgetReport {
        host_total_ram_mib,
        allocated_ram_mib,
        active_rss_mib,
        running_instances,
        utilization_percent,
        warn_threshold_percent: threshold,
        over_budget,
        recommend_eco_mode,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geo_location_presets_and_round_trip() {
        let ist = GeoLocation::preset_by_name("Istanbul").expect("istanbul preset");
        assert!((ist.latitude_deg() - 41.0082).abs() < 0.001);
        assert!((ist.longitude_deg() - 28.9784).abs() < 0.001);
        assert_eq!(GeoLocation::preset_by_name("unknown_city"), None);
    }

    #[test]
    fn proportional_sync_scales_coordinates_between_resolutions() {
        // Center of 1920x1080 -> center of 1280x720
        assert_eq!(scale_touch_coordinate(960, 1920, 1280), 640);
        assert_eq!(scale_touch_coordinate(540, 1080, 720), 360);
        // Edge clamp never exceeds target_extent - 1
        assert_eq!(scale_touch_coordinate(2500, 1920, 1280), 1279);
    }

    #[test]
    fn sync_jitter_stays_within_bounds() {
        let cfg = SyncSessionConfig {
            active: true,
            leader_id: Uuid::nil(),
            follower_ids: vec![Uuid::new_v4()],
            jitter_ms: 60,
            mirror_keyboard: true,
            mirror_touch: true,
            excluded_packages: Vec::new(),
        };
        for seq in 0..32 {
            assert!(cfg.jitter_delay_ms(cfg.follower_ids[0], seq) <= 60);
        }
    }

    #[test]
    fn layout_presets_compute_non_overlapping_rects() {
        let grid = InstanceLayoutPreset::Grid2x2.compute_window_rects(4, 1920, 1080);
        assert_eq!(grid.len(), 4);
        assert_eq!(grid[0], (0, 0, 960, 540));
        assert_eq!(grid[3], (960, 540, 960, 540));

        let master = InstanceLayoutPreset::MainAndSide.compute_window_rects(3, 1920, 1080);
        assert_eq!(master[0], (0, 0, 1280, 1080));
        assert_eq!(master[1], (1280, 0, 640, 540));
        assert_eq!(master[2], (1280, 540, 640, 540));
    }

    #[test]
    fn resource_budget_triggers_oom_guard_and_eco_recommendation() {
        let ok = evaluate_resource_budget(32_000, 4_096, 2_000, 1, 80);
        assert!(!ok.over_budget);
        assert!(!ok.recommend_eco_mode);

        let warn = evaluate_resource_budget(16_000, 13_312, 12_000, 3, 80);
        assert!(warn.over_budget);
        assert!(warn.recommend_eco_mode);
        assert!(warn.utilization_percent >= 80);
    }
}
