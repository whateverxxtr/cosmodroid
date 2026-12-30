//! Linux `org.freedesktop.Notifications` bridge forwarding Android notifications natively
//! into COSMIC's desktop notification center with extracted app icons and click-to-focus actions.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use cosmodroid_core::APP_NAME;
use cosmodroid_proto::DaemonEvent;
use futures_util::StreamExt;
use tokio::sync::{Mutex, broadcast};
use tracing::debug;
use uuid::Uuid;
use zbus::zvariant::Value;

/// Forwards an Android notification to the host Linux desktop via `org.freedesktop.Notifications`.
///
/// Silently returns `Ok(None)` if no desktop D-Bus session bus is active (e.g. headless/CI).
pub async fn forward_android_notification(
    package_name: &str,
    title: &str,
    body: &str,
) -> Result<Option<u32>, zbus::Error> {
    forward_android_notification_rich(package_name, title, body, None).await
}

/// Forwards an Android notification with an optional local PNG icon path and a clickable
/// `"CosmoDroid'da Aç"` default action that focuses the source Android application tab.
pub async fn forward_android_notification_rich(
    package_name: &str,
    title: &str,
    body: &str,
    icon_path: Option<&Path>,
) -> Result<Option<u32>, zbus::Error> {
    let Ok(connection) = zbus::Connection::session().await else {
        debug!("no desktop D-Bus session bus; skipping host notification forward");
        return Ok(None);
    };

    let proxy = zbus::Proxy::new(
        &connection,
        "org.freedesktop.Notifications",
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
    )
    .await?;

    let summary = format!("[{APP_NAME}] {title}");
    let app_icon = icon_path.filter(|p| p.is_file()).map_or_else(
        || "io.github.cosmodroid.CosmoDroid".to_string(),
        |p| p.to_string_lossy().into_owned(),
    );
    let actions: Vec<&str> = vec!["default", "CosmoDroid'da Aç"];
    let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
    hints.insert("category", Value::from("im.received"));
    hints.insert(
        "desktop-entry",
        Value::from("io.github.cosmodroid.CosmoDroid"),
    );
    hints.insert("x-cosmodroid-package", Value::from(package_name));
    if let Some(path) = icon_path.filter(|p| p.is_file()) {
        hints.insert(
            "image-path",
            Value::from(path.to_string_lossy().into_owned()),
        );
    }

    let notification_id: u32 = proxy
        .call(
            "Notify",
            &(
                APP_NAME,
                0u32,
                app_icon.as_str(),
                summary.as_str(),
                body,
                actions,
                hints,
                6000i32,
            ),
        )
        .await?;

    Ok(Some(notification_id))
}

/// Spawns a background D-Bus signal listener for `org.freedesktop.Notifications.ActionInvoked`
/// so clicking a forwarded COSMIC notification jumps straight to that Android app's tab.
pub(crate) fn spawn_notification_action_listener(
    notification_targets: Arc<Mutex<HashMap<u32, (Uuid, String)>>>,
    events: broadcast::Sender<DaemonEvent>,
) {
    tokio::spawn(async move {
        let Ok(connection) = zbus::Connection::session().await else {
            return;
        };
        let Ok(proxy) = zbus::Proxy::new(
            &connection,
            "org.freedesktop.Notifications",
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
        )
        .await
        else {
            return;
        };
        let Ok(mut stream) = proxy.receive_signal("ActionInvoked").await else {
            return;
        };

        while let Some(signal) = stream.next().await {
            if let Ok((notif_id, _action_key)) = signal.body().deserialize::<(u32, String)>()
                && let Some((instance_id, package_name)) =
                    notification_targets.lock().await.remove(&notif_id)
            {
                let _ = events.send(DaemonEvent::NotificationActionClicked {
                    instance_id: instance_id.to_string(),
                    package_name,
                });
            }
        }
    });
}
