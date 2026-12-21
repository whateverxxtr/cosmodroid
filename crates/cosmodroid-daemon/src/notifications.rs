//! Linux `org.freedesktop.Notifications` bridge forwarding Android notifications natively
//! into COSMIC's desktop notification center.

use std::collections::HashMap;

use cosmodroid_core::APP_NAME;
use tracing::debug;
use zbus::zvariant::Value;

/// Forwards an Android notification to the host Linux desktop via `org.freedesktop.Notifications`.
///
/// Silently returns `Ok(None)` if no desktop D-Bus session bus is active (e.g. headless/CI).
pub async fn forward_android_notification(
    package_name: &str,
    title: &str,
    body: &str,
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
    let actions: Vec<&str> = Vec::new();
    let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
    hints.insert("category", Value::from("im.received"));
    hints.insert("x-cosmodroid-package", Value::from(package_name));

    let notification_id: u32 = proxy
        .call(
            "Notify",
            &(
                APP_NAME,
                0u32,
                "io.github.cosmodroid.CosmoDroid",
                summary.as_str(),
                body,
                actions,
                hints,
                5000i32,
            ),
        )
        .await?;

    Ok(Some(notification_id))
}
