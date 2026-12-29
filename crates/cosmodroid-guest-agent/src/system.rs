//! Android guest OS command abstraction (`ShellAndroidSystem` for live Android VMs and
//! `MockAndroidSystem` for fast deterministic testing on Linux hosts).

use std::collections::BTreeMap;
use std::path::Path;

use async_trait::async_trait;
use cosmodroid_proto::{
    GuestTouchAction, GuestTouchPoint, InstalledAppInfo, PackagePart, PackagePartKind,
    VirtualDisplayInfo,
};
use thiserror::Error;
use tokio::process::Command;
use tokio::sync::{Mutex, mpsc};

/// Progress tuple emitted during multi-part Split-APK + OBB installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallStepUpdate {
    pub percent: u8,
    pub stage: String,
}

/// Errors returned by Android guest system operations.
#[derive(Debug, Error)]
pub enum AgentError {
    #[error("Android command '{cmd}' failed: {detail}")]
    CommandFailed { cmd: String, detail: String },

    #[error("invalid install request: {0}")]
    InvalidInput(String),

    #[error("I/O error inside guest agent: {0}")]
    Io(#[from] std::io::Error),
}

/// Uniform async interface for executing Android system actions inside the guest VM.
#[async_trait]
pub trait AndroidSystem: Send + Sync {
    async fn list_installed_apps(
        &self,
        include_system: bool,
    ) -> Result<Vec<InstalledAppInfo>, AgentError>;

    async fn install_package(
        &self,
        package_name: &str,
        parts: &[PackagePart],
        grant_permissions: bool,
        progress_tx: Option<mpsc::UnboundedSender<InstallStepUpdate>>,
    ) -> Result<(), AgentError>;

    async fn uninstall_package(&self, package_name: &str) -> Result<(), AgentError>;

    async fn launch_app(
        &self,
        package_name: &str,
        activity: Option<&str>,
        virtual_display: bool,
    ) -> Result<(), AgentError>;

    async fn open_virtual_display_app(
        &self,
        package_name: &str,
        width: u32,
        height: u32,
        dpi: u32,
    ) -> Result<VirtualDisplayInfo, AgentError>;

    async fn close_virtual_display(&self, display_id: u32) -> Result<(), AgentError>;

    async fn stop_app(&self, package_name: &str) -> Result<(), AgentError>;

    async fn get_foreground_app(&self) -> Result<Option<String>, AgentError>;

    async fn set_clipboard(&self, text: &str) -> Result<(), AgentError>;

    async fn inject_key_event(&self, keycode: u32) -> Result<(), AgentError>;

    async fn inject_touch_events(&self, events: &[GuestTouchPoint]) -> Result<(), AgentError>;

    async fn set_display_mode(
        &self,
        width: u32,
        height: u32,
        dpi: u32,
        refresh_rate_hz: u32,
    ) -> Result<(), AgentError>;

    async fn set_fps_limit(&self, fps_limit: u32, mute_audio: bool) -> Result<(), AgentError>;

    async fn simulate_location(
        &self,
        latitude: f64,
        longitude: f64,
        altitude_m: f64,
    ) -> Result<(), AgentError>;

    async fn simulate_battery(&self, level_percent: u8, charging: bool) -> Result<(), AgentError>;

    async fn set_airplane_mode(&self, enabled: bool) -> Result<(), AgentError>;

    async fn shutdown(&self) -> Result<(), AgentError>;
}

/// Live Android OS executor backed by standard AOSP shell utilities (`pm`, `am`, `wm`, `cmd`, `input`).
#[derive(Debug, Default, Clone)]
pub struct ShellAndroidSystem;

impl ShellAndroidSystem {
    async fn run_cmd(program: &str, args: &[&str]) -> Result<String, AgentError> {
        let output = Command::new(program).args(args).output().await?;
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(AgentError::CommandFailed {
                cmd: format!("{program} {}", args.join(" ")),
                detail: format!("{} {}", stdout.trim(), stderr.trim())
                    .trim()
                    .to_string(),
            });
        }
        Ok(stdout)
    }
}

#[async_trait]
impl AndroidSystem for ShellAndroidSystem {
    async fn list_installed_apps(
        &self,
        include_system: bool,
    ) -> Result<Vec<InstalledAppInfo>, AgentError> {
        let args: &[&str] = if include_system {
            &["list", "packages", "-f"]
        } else {
            &["list", "packages", "-f", "-3"]
        };
        let out = Self::run_cmd("pm", args).await?;
        Ok(parse_pm_packages_list(&out))
    }

    async fn install_package(
        &self,
        package_name: &str,
        parts: &[PackagePart],
        grant_permissions: bool,
        progress_tx: Option<mpsc::UnboundedSender<InstallStepUpdate>>,
    ) -> Result<(), AgentError> {
        let apk_parts: Vec<&PackagePart> = parts
            .iter()
            .filter(|p| matches!(p.kind, PackagePartKind::BaseApk | PackagePartKind::SplitApk))
            .collect();
        if apk_parts.is_empty() {
            return Err(AgentError::InvalidInput(
                "install session requires at least one BaseApk or SplitApk".into(),
            ));
        }

        emit_step(
            progress_tx.as_ref(),
            10,
            "Creating Android PackageInstaller session",
        );
        let total_apk_size: u64 = apk_parts.iter().map(|p| p.size_bytes).sum();
        let size_str = total_apk_size.to_string();
        let mut create_args = vec!["install-create", "-S", &size_str];
        if grant_permissions {
            create_args.push("-g");
        }
        let create_out = Self::run_cmd("pm", &create_args).await?;
        let session_id =
            parse_pm_session_id(&create_out).ok_or_else(|| AgentError::CommandFailed {
                cmd: "pm install-create".into(),
                detail: format!("could not parse session id from: {}", create_out.trim()),
            })?;

        for (idx, part) in apk_parts.iter().enumerate() {
            let pct = u8::try_from(20 + ((idx + 1) * 50) / apk_parts.len()).unwrap_or(70);
            emit_step(
                progress_tx.as_ref(),
                pct,
                format!("Writing split {}", part.filename),
            );
            let split_name = format!("split_{idx}.apk");
            let part_size = part.size_bytes.to_string();
            if let Err(err) = Self::run_cmd(
                "pm",
                &[
                    "install-write",
                    "-S",
                    &part_size,
                    &session_id,
                    &split_name,
                    &part.guest_path,
                ],
            )
            .await
            {
                let _ = Self::run_cmd("pm", &["install-abandon", &session_id]).await;
                return Err(err);
            }
        }

        emit_step(
            progress_tx.as_ref(),
            80,
            "Committing Android package session",
        );
        Self::run_cmd("pm", &["install-commit", &session_id]).await?;

        // Stage OBB expansion assets if included
        let obb_parts: Vec<&PackagePart> = parts
            .iter()
            .filter(|p| matches!(p.kind, PackagePartKind::ObbMain | PackagePartKind::ObbPatch))
            .collect();
        if !obb_parts.is_empty() {
            emit_step(progress_tx.as_ref(), 90, "Copying OBB expansion packs");
            let obb_dir = Path::new("/sdcard/Android/obb").join(package_name);
            tokio::fs::create_dir_all(&obb_dir).await?;
            for obb in obb_parts {
                let dst = obb_dir.join(&obb.filename);
                tokio::fs::copy(&obb.guest_path, &dst).await?;
            }
        }

        emit_step(progress_tx.as_ref(), 100, "Installed");
        Ok(())
    }

    async fn uninstall_package(&self, package_name: &str) -> Result<(), AgentError> {
        let _ = Self::run_cmd("pm", &["uninstall", package_name]).await?;
        Ok(())
    }

    async fn launch_app(
        &self,
        package_name: &str,
        activity: Option<&str>,
        virtual_display: bool,
    ) -> Result<(), AgentError> {
        if virtual_display {
            let _ = self
                .open_virtual_display_app(package_name, 1280, 720, 240)
                .await?;
            return Ok(());
        }
        if let Some(act) = activity {
            let component = format!("{package_name}/{act}");
            let _ = Self::run_cmd("am", &["start", "-n", &component]).await?;
        } else {
            let _ = Self::run_cmd(
                "monkey",
                &[
                    "-p",
                    package_name,
                    "-c",
                    "android.intent.category.LAUNCHER",
                    "1",
                ],
            )
            .await?;
        }
        Ok(())
    }

    async fn open_virtual_display_app(
        &self,
        package_name: &str,
        width: u32,
        height: u32,
        dpi: u32,
    ) -> Result<VirtualDisplayInfo, AgentError> {
        let mode = format!("{width}x{height}/{dpi}");
        let _ = Self::run_cmd(
            "settings",
            &["put", "global", "overlay_display_devices", &mode],
        )
        .await?;
        let display_dump = Self::run_cmd("dumpsys", &["display"])
            .await
            .unwrap_or_default();
        let display_id = parse_virtual_display_id(&display_dump).unwrap_or(2);
        let disp_str = display_id.to_string();
        let _ = Self::run_cmd(
            "am",
            &[
                "start",
                "--display",
                &disp_str,
                "-a",
                "android.intent.action.MAIN",
                "-c",
                "android.intent.category.LAUNCHER",
                package_name,
            ],
        )
        .await?;
        Ok(VirtualDisplayInfo {
            display_id,
            package_name: package_name.to_string(),
            width,
            height,
            dpi,
        })
    }

    async fn close_virtual_display(&self, _display_id: u32) -> Result<(), AgentError> {
        let _ = Self::run_cmd(
            "settings",
            &["put", "global", "overlay_display_devices", "null"],
        )
        .await?;
        Ok(())
    }

    async fn stop_app(&self, package_name: &str) -> Result<(), AgentError> {
        let _ = Self::run_cmd("am", &["force-stop", package_name]).await?;
        Ok(())
    }

    async fn get_foreground_app(&self) -> Result<Option<String>, AgentError> {
        let out = Self::run_cmd("dumpsys", &["activity", "activities"]).await?;
        Ok(parse_foreground_package(&out))
    }

    async fn set_clipboard(&self, text: &str) -> Result<(), AgentError> {
        let _ = Self::run_cmd("cmd", &["clipboard", "set-text", text]).await?;
        Ok(())
    }

    async fn inject_key_event(&self, keycode: u32) -> Result<(), AgentError> {
        let code = keycode.to_string();
        let _ = Self::run_cmd("input", &["keyevent", &code]).await?;
        Ok(())
    }

    async fn inject_touch_events(&self, events: &[GuestTouchPoint]) -> Result<(), AgentError> {
        for pt in events {
            let verb = match pt.action {
                GuestTouchAction::Down => "DOWN",
                GuestTouchAction::Move => "MOVE",
                GuestTouchAction::Up => "UP",
            };
            let x = pt.x_px.to_string();
            let y = pt.y_px.to_string();
            let _ = Self::run_cmd("input", &["touchscreen", "motionevent", verb, &x, &y]).await?;
        }
        Ok(())
    }

    async fn set_display_mode(
        &self,
        width: u32,
        height: u32,
        dpi: u32,
        refresh_rate_hz: u32,
    ) -> Result<(), AgentError> {
        let size = format!("{width}x{height}");
        let density = dpi.to_string();
        let hz = refresh_rate_hz.to_string();
        let _ = Self::run_cmd("wm", &["size", &size]).await?;
        let _ = Self::run_cmd("wm", &["density", &density]).await?;
        let _ = Self::run_cmd("settings", &["put", "system", "peak_refresh_rate", &hz]).await;
        Ok(())
    }

    async fn set_fps_limit(&self, fps_limit: u32, mute_audio: bool) -> Result<(), AgentError> {
        let hz = fps_limit.clamp(5, 240).to_string();
        let _ = Self::run_cmd("settings", &["put", "system", "peak_refresh_rate", &hz]).await?;
        let _ = Self::run_cmd("settings", &["put", "system", "min_refresh_rate", &hz]).await;
        if mute_audio {
            let _ = Self::run_cmd("cmd", &["media_session", "volume", "--set", "0"]).await;
        }
        Ok(())
    }

    async fn simulate_location(
        &self,
        latitude: f64,
        longitude: f64,
        altitude_m: f64,
    ) -> Result<(), AgentError> {
        let lat = latitude.to_string();
        let lon = longitude.to_string();
        let alt = altitude_m.to_string();
        let _ = Self::run_cmd(
            "cmd",
            &[
                "location",
                "providers",
                "set-test-provider-location",
                "gps",
                "--location",
                &format!("{lat},{lon}"),
                "--altitude",
                &alt,
            ],
        )
        .await?;
        Ok(())
    }

    async fn simulate_battery(&self, level_percent: u8, charging: bool) -> Result<(), AgentError> {
        let level = level_percent.min(100).to_string();
        let ac = if charging { "1" } else { "0" };
        let _ = Self::run_cmd("dumpsys", &["battery", "set", "level", &level]).await?;
        let _ = Self::run_cmd("dumpsys", &["battery", "set", "ac", ac]).await?;
        Ok(())
    }

    async fn set_airplane_mode(&self, enabled: bool) -> Result<(), AgentError> {
        let verb = if enabled { "enable" } else { "disable" };
        let _ = Self::run_cmd("cmd", &["connectivity", "airplane-mode", verb]).await?;
        Ok(())
    }

    async fn shutdown(&self) -> Result<(), AgentError> {
        let _ = Self::run_cmd("svc", &["power", "shutdown"]).await?;
        Ok(())
    }
}

/// Parses the highest secondary `VirtualDisplay` ID (`>= 1`) from `dumpsys display` output.
pub fn parse_virtual_display_id(dumpsys_output: &str) -> Option<u32> {
    let mut best: Option<u32> = None;
    for line in dumpsys_output.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Display Id=")
            && let Ok(id) = rest.trim().parse::<u32>()
            && id >= 1
        {
            best = Some(best.map_or(id, |cur| cur.max(id)));
        }
    }
    best
}

/// Parses `Success: created install session [42]` returned by `pm install-create`.
pub fn parse_pm_session_id(output: &str) -> Option<String> {
    let start = output.find('[')?;
    let rest = &output[start + 1..];
    let end = rest.find(']')?;
    let id = rest[..end].trim();
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(id.to_string())
}

/// Parses `pm list packages -f` lines (`package:/data/app/.../base.apk=com.example.app`).
pub fn parse_pm_packages_list(output: &str) -> Vec<InstalledAppInfo> {
    let mut apps = Vec::new();
    for line in output.lines() {
        let Some(rest) = line.trim().strip_prefix("package:") else {
            continue;
        };
        let Some((apk_path, pkg)) = rest.rsplit_once('=') else {
            continue;
        };
        if pkg.is_empty() {
            continue;
        }
        let is_system_app = apk_path.starts_with("/system/")
            || apk_path.starts_with("/system_ext/")
            || apk_path.starts_with("/product/")
            || apk_path.starts_with("/vendor/");

        let label = pkg.rsplit('.').next().unwrap_or(pkg).to_string();

        apps.push(InstalledAppInfo {
            package_name: pkg.to_string(),
            label,
            version_name: String::new(),
            version_code: 0,
            is_system_app,
            icon_png: None,
        });
    }
    apps.sort_by(|a, b| a.package_name.cmp(&b.package_name));
    apps
}

/// Parses the active resumed foreground package from `dumpsys activity activities`.
pub fn parse_foreground_package(dumpsys_output: &str) -> Option<String> {
    for line in dumpsys_output.lines() {
        let trimmed = line.trim();
        if trimmed.contains("topResumedActivity=") || trimmed.contains("mResumedActivity:") {
            // Example: "topResumedActivity=ActivityRecord{abc u0 com.supercell.brawlstars/.GameApp t12}"
            for token in trimmed.split_whitespace() {
                if let Some((pkg, _activity)) = token.split_once('/')
                    && pkg.contains('.')
                    && !pkg.contains('{')
                {
                    return Some(pkg.to_string());
                }
            }
        }
    }
    None
}

fn emit_step(
    tx: Option<&mpsc::UnboundedSender<InstallStepUpdate>>,
    percent: u8,
    stage: impl Into<String>,
) {
    if let Some(sender) = tx {
        let _ = sender.send(InstallStepUpdate {
            percent,
            stage: stage.into(),
        });
    }
}

/// In-memory mock Android system for host-side integration tests and `--mock` development runs.
#[derive(Debug, Default)]
pub struct MockAndroidSystem {
    state: Mutex<MockState>,
}

#[derive(Debug, Default)]
struct MockState {
    apps: BTreeMap<String, InstalledAppInfo>,
    foreground: Option<String>,
    clipboard: String,
    key_events: Vec<u32>,
    touch_events: Vec<GuestTouchPoint>,
    display_mode: Option<(u32, u32, u32, u32)>,
    fps_limit: Option<(u32, bool)>,
    location: Option<(f64, f64, f64)>,
    battery_percent: u8,
    battery_charging: bool,
    airplane_mode: bool,
    next_virtual_display_id: u32,
    virtual_displays: BTreeMap<u32, VirtualDisplayInfo>,
}

impl MockAndroidSystem {
    /// Creates a mock Android guest pre-populated with a baseline launcher & F-Droid entry.
    pub fn with_defaults() -> Self {
        let mut apps = BTreeMap::new();
        apps.insert(
            "com.android.settings".into(),
            InstalledAppInfo {
                package_name: "com.android.settings".into(),
                label: "Settings".into(),
                version_name: "15".into(),
                version_code: 35,
                is_system_app: true,
                icon_png: None,
            },
        );
        apps.insert(
            "org.fdroid.fdroid".into(),
            InstalledAppInfo {
                package_name: "org.fdroid.fdroid".into(),
                label: "F-Droid".into(),
                version_name: "1.22".into(),
                version_code: 1_022_000,
                is_system_app: false,
                icon_png: None,
            },
        );
        Self {
            state: Mutex::new(MockState {
                apps,
                foreground: Some("com.android.launcher3".into()),
                battery_percent: 100,
                battery_charging: true,
                next_virtual_display_id: 2,
                ..MockState::default()
            }),
        }
    }

    pub async fn last_clipboard(&self) -> String {
        self.state.lock().await.clipboard.clone()
    }

    pub async fn recorded_key_events(&self) -> Vec<u32> {
        self.state.lock().await.key_events.clone()
    }

    pub async fn recorded_touch_events(&self) -> Vec<GuestTouchPoint> {
        self.state.lock().await.touch_events.clone()
    }

    pub async fn recorded_fps_limit(&self) -> Option<(u32, bool)> {
        self.state.lock().await.fps_limit
    }

    pub async fn recorded_battery(&self) -> (u8, bool) {
        let st = self.state.lock().await;
        (st.battery_percent, st.battery_charging)
    }

    pub async fn recorded_airplane_mode(&self) -> bool {
        self.state.lock().await.airplane_mode
    }

    pub async fn open_virtual_displays(&self) -> Vec<VirtualDisplayInfo> {
        self.state
            .lock()
            .await
            .virtual_displays
            .values()
            .cloned()
            .collect()
    }
}

#[async_trait]
impl AndroidSystem for MockAndroidSystem {
    async fn list_installed_apps(
        &self,
        include_system: bool,
    ) -> Result<Vec<InstalledAppInfo>, AgentError> {
        let st = self.state.lock().await;
        Ok(st
            .apps
            .values()
            .filter(|a| include_system || !a.is_system_app)
            .cloned()
            .collect())
    }

    async fn install_package(
        &self,
        package_name: &str,
        parts: &[PackagePart],
        _grant_permissions: bool,
        progress_tx: Option<mpsc::UnboundedSender<InstallStepUpdate>>,
    ) -> Result<(), AgentError> {
        if parts.is_empty() {
            return Err(AgentError::InvalidInput("no APK parts provided".into()));
        }
        emit_step(progress_tx.as_ref(), 25, "Staging split APKs");
        emit_step(progress_tx.as_ref(), 75, "Committing mock install");
        let mut st = self.state.lock().await;
        st.apps.insert(
            package_name.to_string(),
            InstalledAppInfo {
                package_name: package_name.to_string(),
                label: package_name
                    .rsplit('.')
                    .next()
                    .unwrap_or(package_name)
                    .to_string(),
                version_name: "1.0".into(),
                version_code: 1,
                is_system_app: false,
                icon_png: None,
            },
        );
        emit_step(progress_tx.as_ref(), 100, "Installed");
        Ok(())
    }

    async fn uninstall_package(&self, package_name: &str) -> Result<(), AgentError> {
        let mut st = self.state.lock().await;
        st.apps.remove(package_name);
        if st.foreground.as_deref() == Some(package_name) {
            st.foreground = None;
        }
        Ok(())
    }

    async fn launch_app(
        &self,
        package_name: &str,
        _activity: Option<&str>,
        virtual_display: bool,
    ) -> Result<(), AgentError> {
        if virtual_display {
            let _ = self
                .open_virtual_display_app(package_name, 1280, 720, 240)
                .await?;
            return Ok(());
        }
        let mut st = self.state.lock().await;
        st.foreground = Some(package_name.to_string());
        Ok(())
    }

    async fn open_virtual_display_app(
        &self,
        package_name: &str,
        width: u32,
        height: u32,
        dpi: u32,
    ) -> Result<VirtualDisplayInfo, AgentError> {
        let mut st = self.state.lock().await;
        let display_id = st.next_virtual_display_id.max(2);
        st.next_virtual_display_id = display_id.saturating_add(1);
        let info = VirtualDisplayInfo {
            display_id,
            package_name: package_name.to_string(),
            width,
            height,
            dpi,
        };
        st.virtual_displays.insert(display_id, info.clone());
        st.foreground = Some(package_name.to_string());
        Ok(info)
    }

    async fn close_virtual_display(&self, display_id: u32) -> Result<(), AgentError> {
        self.state.lock().await.virtual_displays.remove(&display_id);
        Ok(())
    }

    async fn stop_app(&self, package_name: &str) -> Result<(), AgentError> {
        let mut st = self.state.lock().await;
        if st.foreground.as_deref() == Some(package_name) {
            st.foreground = None;
        }
        Ok(())
    }

    async fn get_foreground_app(&self) -> Result<Option<String>, AgentError> {
        Ok(self.state.lock().await.foreground.clone())
    }

    async fn set_clipboard(&self, text: &str) -> Result<(), AgentError> {
        self.state.lock().await.clipboard = text.to_string();
        Ok(())
    }

    async fn inject_key_event(&self, keycode: u32) -> Result<(), AgentError> {
        self.state.lock().await.key_events.push(keycode);
        Ok(())
    }

    async fn inject_touch_events(&self, events: &[GuestTouchPoint]) -> Result<(), AgentError> {
        self.state
            .lock()
            .await
            .touch_events
            .extend_from_slice(events);
        Ok(())
    }

    async fn set_display_mode(
        &self,
        width: u32,
        height: u32,
        dpi: u32,
        refresh_rate_hz: u32,
    ) -> Result<(), AgentError> {
        self.state.lock().await.display_mode = Some((width, height, dpi, refresh_rate_hz));
        Ok(())
    }

    async fn set_fps_limit(&self, fps_limit: u32, mute_audio: bool) -> Result<(), AgentError> {
        self.state.lock().await.fps_limit = Some((fps_limit, mute_audio));
        Ok(())
    }

    async fn simulate_location(
        &self,
        latitude: f64,
        longitude: f64,
        altitude_m: f64,
    ) -> Result<(), AgentError> {
        self.state.lock().await.location = Some((latitude, longitude, altitude_m));
        Ok(())
    }

    async fn simulate_battery(&self, level_percent: u8, charging: bool) -> Result<(), AgentError> {
        let mut st = self.state.lock().await;
        st.battery_percent = level_percent.min(100);
        st.battery_charging = charging;
        Ok(())
    }

    async fn set_airplane_mode(&self, enabled: bool) -> Result<(), AgentError> {
        self.state.lock().await.airplane_mode = enabled;
        Ok(())
    }

    async fn shutdown(&self) -> Result<(), AgentError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pm_install_create_session_id() {
        assert_eq!(
            parse_pm_session_id("Success: created install session [184729]\n").as_deref(),
            Some("184729")
        );
        assert_eq!(parse_pm_session_id("Failure: error"), None);
    }

    #[test]
    fn parses_pm_packages_with_system_classification() {
        let sample = "\
package:/system/priv-app/Settings/Settings.apk=com.android.settings
package:/data/app/~~abc/org.fdroid.fdroid-1/base.apk=org.fdroid.fdroid
";
        let apps = parse_pm_packages_list(sample);
        assert_eq!(apps.len(), 2);
        assert!(apps[0].is_system_app);
        assert_eq!(apps[0].package_name, "com.android.settings");
        assert!(!apps[1].is_system_app);
        assert_eq!(apps[1].package_name, "org.fdroid.fdroid");
    }

    #[test]
    fn parses_top_resumed_activity_package() {
        let sample = "  topResumedActivity=ActivityRecord{7a1b u0 com.supercell.brawlstars/com.supercell.titan.GameApp t42}\n";
        assert_eq!(
            parse_foreground_package(sample).as_deref(),
            Some("com.supercell.brawlstars")
        );
    }

    #[test]
    fn parses_secondary_virtual_display_id() {
        let sample = "  Display Id=0\n  Display Id=2\n  Display Id=4\n";
        assert_eq!(parse_virtual_display_id(sample), Some(4));
        assert_eq!(parse_virtual_display_id("  Display Id=0\n"), None);
    }
}
