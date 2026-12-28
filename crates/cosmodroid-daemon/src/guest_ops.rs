//! Guest-agent RPC forwarding handlers executed by [`Orchestrator`].

use std::path::Path;

use cosmodroid_proto::{
    DaemonEvent, DaemonResponse, GuestEvent, GuestRequest, GuestResponse, PackagePart,
    PackagePartKind,
};
use uuid::Uuid;

use crate::Orchestrator;
use crate::guest_client::{GuestClient, GuestEndpoint};
use crate::notifications::forward_android_notification;

impl Orchestrator {
    /// Resolves whether an instance's guest agent should be reached via a local Unix socket
    /// (`$XDG_RUNTIME_DIR/cosmodroid/guest-<uuid>.sock`, if present) or production `AF_VSOCK`.
    pub fn resolve_guest_endpoint(&self, instance_id: Uuid, vsock_cid: u32) -> GuestEndpoint {
        let unix_candidate = self
            .paths
            .runtime_dir
            .join(format!("guest-{instance_id}.sock"));
        if unix_candidate.exists() {
            GuestEndpoint::UnixSocket(unix_candidate)
        } else {
            GuestEndpoint::vsock(vsock_cid)
        }
    }

    pub(crate) async fn handle_list_guest_apps(
        &self,
        instance_id: &str,
        include_system: bool,
    ) -> DaemonResponse {
        let mut client = match self.connect_guest(instance_id).await {
            Ok((client, _)) => client,
            Err((code, message)) => return DaemonResponse::Error { code, message },
        };

        match client.list_installed_apps(include_system).await {
            Ok(apps) => DaemonResponse::GuestApps { apps },
            Err(err) => DaemonResponse::Error {
                code: "guest_rpc_failed".into(),
                message: err.to_string(),
            },
        }
    }

    pub(crate) async fn handle_install_local_apk(
        &self,
        instance_id: &str,
        package_name: String,
        apk_paths: Vec<String>,
        grant_permissions: bool,
    ) -> DaemonResponse {
        if apk_paths.is_empty() {
            return DaemonResponse::Error {
                code: "invalid_request".into(),
                message: "at least one APK or OBB path is required".into(),
            };
        }

        let (mut client, uuid) = match self.connect_guest(instance_id).await {
            Ok(pair) => pair,
            Err((code, message)) => return DaemonResponse::Error { code, message },
        };

        let expanded_paths = match self.expand_bundle_inputs(apk_paths) {
            Ok(paths) => paths,
            Err((code, message)) => return DaemonResponse::Error { code, message },
        };

        let parts: Vec<PackagePart> = expanded_paths
            .into_iter()
            .enumerate()
            .map(|(idx, guest_path)| {
                let p = Path::new(&guest_path);
                let filename = p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("part.apk")
                    .to_string();
                let is_obb = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("obb"));
                let kind = if is_obb {
                    if filename.starts_with("patch.") {
                        PackagePartKind::ObbPatch
                    } else {
                        PackagePartKind::ObbMain
                    }
                } else if idx == 0 {
                    PackagePartKind::BaseApk
                } else {
                    PackagePartKind::SplitApk
                };
                let size_bytes = std::fs::metadata(p).map_or(0, |m| m.len());

                PackagePart {
                    kind,
                    filename,
                    guest_path,
                    size_bytes,
                    sha256: String::new(),
                }
            })
            .collect();

        let session_id = Uuid::new_v4().to_string();
        let pkg_for_events = package_name.clone();
        let events_tx = self.events.clone();
        let inst_str = uuid.to_string();

        match client
            .install_package(
                session_id,
                package_name,
                parts,
                grant_permissions,
                move |evt| {
                    forward_guest_event(&events_tx, &inst_str, &pkg_for_events, evt);
                },
            )
            .await
        {
            Ok(()) => DaemonResponse::Ok,
            Err(err) => DaemonResponse::Error {
                code: "install_failed".into(),
                message: err.to_string(),
            },
        }
    }

    pub(crate) async fn handle_launch_app(
        &self,
        instance_id: &str,
        package_name: String,
        single_window: bool,
    ) -> DaemonResponse {
        let (mut client, uuid) = match self.connect_guest(instance_id).await {
            Ok(pair) => pair,
            Err((code, message)) => return DaemonResponse::Error { code, message },
        };

        match client
            .call(GuestRequest::LaunchApp {
                package_name: package_name.clone(),
                activity: None,
                virtual_display: single_window,
            })
            .await
        {
            Ok(GuestResponse::Ok) => {
                let _ = self.events.send(DaemonEvent::ForegroundPackageChanged {
                    instance_id: uuid.to_string(),
                    package_name,
                });
                DaemonResponse::Ok
            }
            Ok(GuestResponse::Error { code, message }) => DaemonResponse::Error { code, message },
            Ok(_) => DaemonResponse::Error {
                code: "unexpected_reply".into(),
                message: "unexpected reply from guest agent".into(),
            },
            Err(err) => DaemonResponse::Error {
                code: "guest_rpc_failed".into(),
                message: err.to_string(),
            },
        }
    }

    pub(crate) async fn handle_simple_guest_rpc(
        &self,
        instance_id: &str,
        request: GuestRequest,
    ) -> DaemonResponse {
        let (mut client, _) = match self.connect_guest(instance_id).await {
            Ok(pair) => pair,
            Err((code, message)) => return DaemonResponse::Error { code, message },
        };

        match client.call(request).await {
            Ok(GuestResponse::Ok) => DaemonResponse::Ok,
            Ok(GuestResponse::Error { code, message }) => DaemonResponse::Error { code, message },
            Ok(_) => DaemonResponse::Error {
                code: "unexpected_reply".into(),
                message: "unexpected reply from guest agent".into(),
            },
            Err(err) => DaemonResponse::Error {
                code: "guest_rpc_failed".into(),
                message: err.to_string(),
            },
        }
    }

    pub(crate) async fn connect_guest(
        &self,
        instance_id: &str,
    ) -> Result<(GuestClient, Uuid), (String, String)> {
        let Ok(uuid) = Uuid::parse_str(instance_id) else {
            return Err((
                "invalid_uuid".into(),
                format!("'{instance_id}' is not a valid instance UUID"),
            ));
        };

        let config = self
            .repo
            .get_instance(uuid)
            .map_err(|err| ("not_found".into(), err.to_string()))?;

        let endpoint = self.resolve_guest_endpoint(uuid, config.vsock_cid);
        let client = GuestClient::connect(&endpoint).await.map_err(|err| {
            (
                "guest_unreachable".into(),
                format!(
                    "could not connect to guest agent for '{}': {err}",
                    config.name
                ),
            )
        })?;

        Ok((client, uuid))
    }
}

fn forward_guest_event(
    events_tx: &tokio::sync::broadcast::Sender<DaemonEvent>,
    instance_id: &str,
    package_name: &str,
    evt: GuestEvent,
) {
    match evt {
        GuestEvent::InstallProgress { percent, stage, .. } => {
            let _ = events_tx.send(DaemonEvent::AppInstallProgress {
                instance_id: instance_id.to_string(),
                package_name: package_name.to_string(),
                percent,
                stage,
            });
        }
        GuestEvent::ForegroundAppChanged { package_name } => {
            let _ = events_tx.send(DaemonEvent::ForegroundPackageChanged {
                instance_id: instance_id.to_string(),
                package_name,
            });
        }
        GuestEvent::NotificationPosted {
            package_name,
            title,
            body,
        } => {
            let _ = events_tx.send(DaemonEvent::AndroidNotification {
                instance_id: instance_id.to_string(),
                package_name: package_name.clone(),
                title: title.clone(),
                body: body.clone(),
            });
            tokio::spawn(async move {
                let _ = forward_android_notification(&package_name, &title, &body).await;
            });
        }
        GuestEvent::AgentReady { .. } | GuestEvent::ClipboardChanged { .. } => {}
    }
}
