//! Native COSMIC / Wayland System Tray (`org.kde.StatusNotifierItem`) service over session D-Bus.
//!
//! Registers a lightweight Status Area icon in COSMIC's top panel with zero external tray crates:
//! shows live background engine status (Ready / Eco-Sleep / Standby) and launches or wakes
//! `cosmodroid-ui` on click.

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::RwLock;
use tracing::{debug, info};

/// Handle to the live `StatusNotifierItem` D-Bus registration in COSMIC's top bar.
#[derive(Clone, Default)]
pub struct TrayHandle {
    registered: Arc<AtomicBool>,
    status_text: Arc<RwLock<String>>,
}

impl TrayHandle {
    /// Returns whether `CosmoDroid` is currently registered with `org.kde.StatusNotifierWatcher`.
    #[must_use]
    pub fn is_registered(&self) -> bool {
        self.registered.load(Ordering::Relaxed)
    }

    /// Updates the tooltip subtitle shown when hovering the COSMIC Status Area tray icon.
    pub async fn set_status_text(&self, text: impl Into<String>) {
        *self.status_text.write().await = text.into();
    }

    /// Spawns the `org.kde.StatusNotifierItem` D-Bus service in the background when enabled.
    ///
    /// Safely no-ops in headless / CI sessions where no desktop D-Bus session bus is present.
    pub fn spawn_if_enabled(enabled: bool) -> Self {
        let handle = Self {
            registered: Arc::new(AtomicBool::new(false)),
            status_text: Arc::new(RwLock::new("Android Motoru Hazır".into())),
        };
        if !enabled {
            return handle;
        }
        let cloned = handle.clone();
        tokio::spawn(async move {
            if let Err(err) = run_status_notifier_item(cloned).await {
                debug!(%err, "StatusNotifierItem tray registration unavailable (headless or no watcher)");
            }
        });
        handle
    }
}

struct CosmoDroidStatusItem {
    status_text: Arc<RwLock<String>>,
}

type TrayIconPixmap = Vec<(i32, i32, Vec<u8>)>;
type TrayToolTip = (String, TrayIconPixmap, String, String);

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl CosmoDroidStatusItem {
    #[zbus(property)]
    #[allow(clippy::unused_self)]
    fn category(&self) -> &'static str {
        "ApplicationStatus"
    }

    #[zbus(property)]
    #[allow(clippy::unused_self)]
    fn id(&self) -> &'static str {
        "io.github.cosmodroid.CosmoDroid"
    }

    #[zbus(property)]
    #[allow(clippy::unused_self)]
    fn title(&self) -> &'static str {
        "CosmoDroid"
    }

    #[zbus(property)]
    #[allow(clippy::unused_self)]
    fn status(&self) -> &'static str {
        "Active"
    }

    #[zbus(property)]
    #[allow(clippy::unused_self)]
    fn icon_name(&self) -> &'static str {
        "io.github.cosmodroid.CosmoDroid"
    }

    #[zbus(property)]
    #[allow(clippy::unused_self)]
    fn icon_theme_path(&self) -> &'static str {
        ""
    }

    #[zbus(property)]
    #[allow(clippy::unused_self)]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property)]
    async fn tool_tip(&self) -> TrayToolTip {
        let body = self.status_text.read().await.clone();
        (
            "io.github.cosmodroid.CosmoDroid".to_string(),
            Vec::new(),
            "CosmoDroid".to_string(),
            body,
        )
    }

    #[allow(clippy::unused_self)]
    fn activate(&self, x: i32, y: i32) {
        let _ = (x, y);
        launch_or_focus_ui();
    }

    #[allow(clippy::unused_self)]
    fn secondary_activate(&self, x: i32, y: i32) {
        let _ = (x, y);
        launch_or_focus_ui();
    }

    #[allow(clippy::unused_self)]
    fn scroll(&self, delta: i32, orientation: &str) {
        let _ = (delta, orientation);
    }
}

async fn run_status_notifier_item(handle: TrayHandle) -> Result<(), zbus::Error> {
    let bus_name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());
    let item = CosmoDroidStatusItem {
        status_text: Arc::clone(&handle.status_text),
    };

    let connection = zbus::connection::Builder::session()?
        .name(bus_name.as_str())?
        .serve_at("/StatusNotifierItem", item)?
        .build()
        .await?;

    let watcher = zbus::Proxy::new(
        &connection,
        "org.kde.StatusNotifierWatcher",
        "/StatusNotifierWatcher",
        "org.kde.StatusNotifierWatcher",
    )
    .await?;

    let _: () = watcher
        .call("RegisterStatusNotifierItem", &(bus_name.as_str(),))
        .await?;

    handle.registered.store(true, Ordering::Relaxed);
    info!(bus_name, "registered CosmoDroid COSMIC system tray icon");

    // Keep the D-Bus connection alive for the lifetime of the daemon process
    std::future::pending::<()>().await;
    Ok(())
}

fn launch_or_focus_ui() {
    let candidate = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("cosmodroid-ui")))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("cosmodroid-ui"));

    let _ = std::process::Command::new(candidate)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn disabled_tray_handle_updates_status_without_dbus() {
        let handle = TrayHandle::spawn_if_enabled(false);
        assert!(!handle.is_registered());
        handle.set_status_text("Eco-Uyku (0 FPS)").await;
        assert_eq!(*handle.status_text.read().await, "Eco-Uyku (0 FPS)");
    }
}
