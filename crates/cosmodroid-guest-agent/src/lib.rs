//! Lightweight Rust RPC daemon designed to run inside the Android guest VM over
//! `virtio-vsock` (`AF_VSOCK` port `5500`) or Unix domain sockets for host-side testing.

pub mod system;

use std::path::Path;
use std::sync::Arc;

use cosmodroid_proto::{
    Envelope, GuestEvent, GuestRequest, GuestResponse, PROTOCOL_VERSION, Payload, ProtoError,
    read_frame, write_frame,
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::UnixListener;
use tokio::sync::{mpsc, watch};
use tokio_vsock::{VMADDR_CID_ANY, VsockAddr, VsockListener};
use tracing::{debug, info, warn};

pub use system::{
    AgentError, AndroidSystem, InstallStepUpdate, MockAndroidSystem, ShellAndroidSystem,
};

/// Runtime metadata advertised by the guest agent during `Handshake`.
#[derive(Debug, Clone)]
pub struct AgentIdentity {
    pub agent_version: String,
    pub android_api_level: u32,
    pub android_abi: String,
}

impl Default for AgentIdentity {
    fn default() -> Self {
        Self {
            agent_version: env!("COSMODROID_EFFECTIVE_VERSION").into(),
            android_api_level: 35,
            android_abi: "x86_64".into(),
        }
    }
}

/// Dispatches a single [`GuestRequest`] against `system` and optionally emits progress events.
pub async fn dispatch_request(
    identity: &AgentIdentity,
    system: &dyn AndroidSystem,
    request: &GuestRequest,
    event_tx: Option<mpsc::UnboundedSender<GuestEvent>>,
) -> GuestResponse {
    match request {
        GuestRequest::Handshake {
            host_version,
            protocol_version,
        } => handle_handshake(identity, host_version, *protocol_version),
        GuestRequest::Ping { timestamp_ms } => {
            debug!(timestamp_ms, "guest agent ping");
            GuestResponse::Pong {
                echo_timestamp_ms: *timestamp_ms,
            }
        }
        GuestRequest::ListInstalledApps { include_system } => {
            match system.list_installed_apps(*include_system).await {
                Ok(apps) => GuestResponse::InstalledApps { apps },
                Err(err) => agent_err("list_apps_failed", &err),
            }
        }
        GuestRequest::InstallPackage {
            session_id,
            package_name,
            parts,
            grant_permissions,
        } => {
            handle_install_request(
                system,
                session_id,
                package_name,
                parts,
                *grant_permissions,
                event_tx,
            )
            .await
        }
        GuestRequest::UninstallPackage { package_name } => ok_or_err(
            "uninstall_failed",
            system.uninstall_package(package_name).await,
        ),
        GuestRequest::LaunchApp {
            package_name,
            activity,
            virtual_display,
        } => ok_or_err(
            "launch_failed",
            system
                .launch_app(package_name, activity.as_deref(), *virtual_display)
                .await,
        ),
        GuestRequest::OpenVirtualDisplayApp {
            package_name,
            width,
            height,
            dpi,
        } => match system
            .open_virtual_display_app(package_name, *width, *height, *dpi)
            .await
        {
            Ok(info) => GuestResponse::VirtualDisplayOpened { info },
            Err(err) => agent_err("virtual_display_failed", &err),
        },
        GuestRequest::CloseVirtualDisplay { display_id } => ok_or_err(
            "virtual_display_close_failed",
            system.close_virtual_display(*display_id).await,
        ),
        GuestRequest::StopApp { package_name } => {
            ok_or_err("stop_app_failed", system.stop_app(package_name).await)
        }
        GuestRequest::GetForegroundApp => match system.get_foreground_app().await {
            Ok(package_name) => GuestResponse::ForegroundApp { package_name },
            Err(err) => agent_err("foreground_query_failed", &err),
        },
        other => dispatch_device_request(system, other).await,
    }
}

async fn dispatch_device_request(
    system: &dyn AndroidSystem,
    request: &GuestRequest,
) -> GuestResponse {
    match request {
        GuestRequest::SetClipboard { text } => {
            ok_or_err("clipboard_failed", system.set_clipboard(text).await)
        }
        GuestRequest::InjectKeyEvent { keycode } => {
            ok_or_err("keyevent_failed", system.inject_key_event(*keycode).await)
        }
        GuestRequest::InjectTouchEvents { events } => ok_or_err(
            "touch_inject_failed",
            system.inject_touch_events(events).await,
        ),
        GuestRequest::SetDisplayMode {
            width,
            height,
            dpi,
            refresh_rate_hz,
        } => ok_or_err(
            "display_mode_failed",
            system
                .set_display_mode(*width, *height, *dpi, *refresh_rate_hz)
                .await,
        ),
        GuestRequest::SetFpsLimit {
            fps_limit,
            mute_audio,
        } => ok_or_err(
            "fps_limit_failed",
            system.set_fps_limit(*fps_limit, *mute_audio).await,
        ),
        GuestRequest::SimulateLocation {
            latitude,
            longitude,
            altitude_m,
        } => ok_or_err(
            "location_failed",
            system
                .simulate_location(*latitude, *longitude, *altitude_m)
                .await,
        ),
        GuestRequest::SimulateBattery {
            level_percent,
            charging,
        } => ok_or_err(
            "battery_failed",
            system.simulate_battery(*level_percent, *charging).await,
        ),
        GuestRequest::SetAirplaneMode { enabled } => ok_or_err(
            "airplane_mode_failed",
            system.set_airplane_mode(*enabled).await,
        ),
        GuestRequest::Shutdown => ok_or_err("shutdown_failed", system.shutdown().await),
        _ => GuestResponse::Error {
            code: "unsupported_request".into(),
            message: "unhandled guest request".into(),
        },
    }
}

fn handle_handshake(
    identity: &AgentIdentity,
    host_version: &str,
    protocol_version: u32,
) -> GuestResponse {
    info!(
        host_version,
        protocol_version, "guest agent received handshake"
    );
    if protocol_version != PROTOCOL_VERSION {
        return GuestResponse::Error {
            code: "protocol_mismatch".into(),
            message: format!(
                "unsupported protocol version {protocol_version}, agent speaks v{PROTOCOL_VERSION}"
            ),
        };
    }
    GuestResponse::HandshakeAck {
        agent_version: identity.agent_version.clone(),
        protocol_version: PROTOCOL_VERSION,
        android_api_level: identity.android_api_level,
        android_abi: identity.android_abi.clone(),
    }
}

async fn handle_install_request(
    system: &dyn AndroidSystem,
    session_id: &str,
    package_name: &str,
    parts: &[cosmodroid_proto::PackagePart],
    grant_permissions: bool,
    event_tx: Option<mpsc::UnboundedSender<GuestEvent>>,
) -> GuestResponse {
    let (step_tx, mut step_rx) = mpsc::unbounded_channel::<InstallStepUpdate>();
    let session_owned = session_id.to_string();
    let forwarder = tokio::spawn(async move {
        while let Some(step) = step_rx.recv().await {
            if let Some(ref tx) = event_tx {
                let _ = tx.send(GuestEvent::InstallProgress {
                    session_id: session_owned.clone(),
                    percent: step.percent,
                    stage: step.stage,
                });
            }
        }
    });

    let res = system
        .install_package(package_name, parts, grant_permissions, Some(step_tx))
        .await;
    let _ = forwarder.await;

    ok_or_err("install_failed", res)
}

fn ok_or_err(code: &str, result: Result<(), AgentError>) -> GuestResponse {
    match result {
        Ok(()) => GuestResponse::Ok,
        Err(err) => agent_err(code, &err),
    }
}

fn agent_err(code: &str, err: &AgentError) -> GuestResponse {
    GuestResponse::Error {
        code: code.to_string(),
        message: err.to_string(),
    }
}

/// Serves framed `MessagePack` RPC requests on a single connection stream until EOF or `Shutdown`.
pub async fn serve_connection<S>(
    mut stream: S,
    identity: &AgentIdentity,
    system: &dyn AndroidSystem,
) -> Result<(), ProtoError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    loop {
        let envelope = match read_frame(&mut stream).await {
            Ok(env) => env,
            Err(ProtoError::Io(err)) if err.kind() == std::io::ErrorKind::UnexpectedEof => {
                return Ok(());
            }
            Err(err) => return Err(err),
        };

        if let Payload::Request(req) = envelope.payload {
            let is_shutdown = matches!(req, GuestRequest::Shutdown);
            let (evt_tx, mut evt_rx) = mpsc::unbounded_channel();
            let response = dispatch_request(identity, system, &req, Some(evt_tx)).await;

            // Flush any queued progress events before returning the terminal response frame
            while let Ok(evt) = evt_rx.try_recv() {
                write_frame(
                    &mut stream,
                    &Envelope {
                        id: 0,
                        payload: Payload::Event(evt),
                    },
                )
                .await?;
            }

            let reply = Envelope {
                id: envelope.id,
                payload: Payload::Response(response),
            };
            write_frame(&mut stream, &reply).await?;

            if is_shutdown {
                return Ok(());
            }
        }
    }
}

/// Runs the production `AF_VSOCK` accept loop inside an Android guest VM.
pub async fn serve_vsock(
    port: u32,
    identity: AgentIdentity,
    system: Arc<dyn AndroidSystem>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Result<(), std::io::Error> {
    let listener = VsockListener::bind(VsockAddr::new(VMADDR_CID_ANY, port))?;
    info!(port, "cosmodroid-guest-agent listening on AF_VSOCK");

    loop {
        tokio::select! {
            accept = listener.accept() => {
                match accept {
                    Ok((stream, peer)) => {
                        info!(?peer, "accepted host vsock connection");
                        let id = identity.clone();
                        let sys = Arc::clone(&system);
                        tokio::spawn(async move {
                            if let Err(err) = serve_connection(stream, &id, sys.as_ref()).await {
                                debug!(%err, "vsock client disconnected");
                            }
                        });
                    }
                    Err(err) => warn!(%err, "vsock accept failed"),
                }
            }
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
        }
    }
    Ok(())
}

/// Runs a Unix domain socket accept loop (used for local development & host-side integration tests).
pub async fn serve_unix_socket(
    socket_path: &Path,
    identity: AgentIdentity,
    system: Arc<dyn AndroidSystem>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Result<(), std::io::Error> {
    if let Some(parent) = socket_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    if socket_path.exists() {
        let _ = tokio::fs::remove_file(socket_path).await;
    }

    let listener = UnixListener::bind(socket_path)?;
    info!(socket = %socket_path.display(), "cosmodroid-guest-agent listening on Unix socket");

    loop {
        tokio::select! {
            accept = listener.accept() => {
                match accept {
                    Ok((stream, _)) => {
                        let id = identity.clone();
                        let sys = Arc::clone(&system);
                        tokio::spawn(async move {
                            if let Err(err) = serve_connection(stream, &id, sys.as_ref()).await {
                                debug!(%err, "guest-agent unix client disconnected");
                            }
                        });
                    }
                    Err(err) => warn!(%err, "unix accept failed"),
                }
            }
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
        }
    }

    let _ = tokio::fs::remove_file(socket_path).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmodroid_proto::{PackagePart, PackagePartKind, keycodes};

    async fn rpc(host: &mut tokio::io::DuplexStream, id: u64, req: GuestRequest) -> GuestResponse {
        write_frame(
            host,
            &Envelope {
                id,
                payload: Payload::Request(req),
            },
        )
        .await
        .unwrap();
        let Payload::Response(resp) = read_frame(host).await.unwrap().payload else {
            panic!("expected response frame");
        };
        resp
    }

    #[tokio::test]
    async fn guest_agent_handles_handshake_install_launch_keyevent_and_clipboard() {
        let (mut host, guest) = tokio::io::duplex(8192);
        let identity = AgentIdentity::default();
        let mock = Arc::new(MockAndroidSystem::with_defaults());
        let mock_server = Arc::clone(&mock);

        let server_task =
            tokio::spawn(
                async move { serve_connection(guest, &identity, mock_server.as_ref()).await },
            );

        assert!(matches!(
            rpc(
                &mut host,
                1,
                GuestRequest::Handshake {
                    host_version: "0.1.0".into(),
                    protocol_version: PROTOCOL_VERSION,
                },
            )
            .await,
            GuestResponse::HandshakeAck { .. }
        ));

        write_frame(
            &mut host,
            &Envelope {
                id: 2,
                payload: Payload::Request(GuestRequest::InstallPackage {
                    session_id: "sess-1".into(),
                    package_name: "com.example.racing".into(),
                    parts: vec![PackagePart {
                        kind: PackagePartKind::BaseApk,
                        filename: "base.apk".into(),
                        guest_path: "/mnt/cosmodroid/base.apk".into(),
                        size_bytes: 1024,
                        sha256: "a".repeat(64),
                    }],
                    grant_permissions: true,
                }),
            },
        )
        .await
        .unwrap();

        let mut progress_count = 0usize;
        loop {
            match read_frame(&mut host).await.unwrap().payload {
                Payload::Event(GuestEvent::InstallProgress { .. }) => progress_count += 1,
                Payload::Response(GuestResponse::Ok) => break,
                other => panic!("unexpected frame: {other:?}"),
            }
        }
        assert!(progress_count >= 2);

        assert_eq!(
            rpc(
                &mut host,
                3,
                GuestRequest::LaunchApp {
                    package_name: "com.example.racing".into(),
                    activity: None,
                    virtual_display: false,
                },
            )
            .await,
            GuestResponse::Ok
        );
        assert_eq!(
            rpc(&mut host, 4, GuestRequest::GetForegroundApp).await,
            GuestResponse::ForegroundApp {
                package_name: Some("com.example.racing".into())
            }
        );
        let _ = rpc(
            &mut host,
            5,
            GuestRequest::InjectKeyEvent {
                keycode: keycodes::KEYCODE_BACK,
            },
        )
        .await;
        let _ = rpc(
            &mut host,
            6,
            GuestRequest::SetClipboard {
                text: "hello-cosmic".into(),
            },
        )
        .await;

        assert_eq!(mock.last_clipboard().await, "hello-cosmic");
        assert_eq!(
            mock.recorded_key_events().await,
            vec![keycodes::KEYCODE_BACK]
        );

        let _ = rpc(&mut host, 7, GuestRequest::Shutdown).await;
        server_task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn guest_agent_injects_multitouch_events() {
        let (mut host, guest) = tokio::io::duplex(4096);
        let identity = AgentIdentity::default();
        let mock = Arc::new(MockAndroidSystem::with_defaults());
        let mock_server = Arc::clone(&mock);
        let server_task =
            tokio::spawn(
                async move { serve_connection(guest, &identity, mock_server.as_ref()).await },
            );

        let touch_points = vec![
            cosmodroid_proto::GuestTouchPoint {
                slot: 0,
                tracking_id: 1,
                x_px: 320,
                y_px: 810,
                action: cosmodroid_proto::GuestTouchAction::Down,
            },
            cosmodroid_proto::GuestTouchPoint {
                slot: 1,
                tracking_id: 2,
                x_px: 1440,
                y_px: 540,
                action: cosmodroid_proto::GuestTouchAction::Move,
            },
        ];

        assert_eq!(
            rpc(
                &mut host,
                1,
                GuestRequest::InjectTouchEvents {
                    events: touch_points.clone(),
                },
            )
            .await,
            GuestResponse::Ok
        );
        assert_eq!(mock.recorded_touch_events().await, touch_points);

        let _ = rpc(&mut host, 2, GuestRequest::Shutdown).await;
        server_task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn guest_agent_handles_virtual_display_eco_fps_and_sensors() {
        let (mut host, guest) = tokio::io::duplex(4096);
        let identity = AgentIdentity::default();
        let mock = Arc::new(MockAndroidSystem::with_defaults());
        let mock_server = Arc::clone(&mock);
        let server_task =
            tokio::spawn(
                async move { serve_connection(guest, &identity, mock_server.as_ref()).await },
            );

        let opened = rpc(
            &mut host,
            1,
            GuestRequest::OpenVirtualDisplayApp {
                package_name: "org.fdroid.fdroid".into(),
                width: 1280,
                height: 720,
                dpi: 240,
            },
        )
        .await;
        let display_id = match opened {
            GuestResponse::VirtualDisplayOpened { info } => {
                assert_eq!(info.package_name, "org.fdroid.fdroid");
                assert_eq!(info.width, 1280);
                info.display_id
            }
            other => panic!("expected VirtualDisplayOpened, got {other:?}"),
        };

        assert_eq!(
            rpc(
                &mut host,
                2,
                GuestRequest::SetFpsLimit {
                    fps_limit: 10,
                    mute_audio: true,
                },
            )
            .await,
            GuestResponse::Ok
        );
        assert_eq!(
            rpc(
                &mut host,
                3,
                GuestRequest::SimulateBattery {
                    level_percent: 42,
                    charging: false,
                },
            )
            .await,
            GuestResponse::Ok
        );
        assert_eq!(
            rpc(
                &mut host,
                4,
                GuestRequest::SetAirplaneMode { enabled: true },
            )
            .await,
            GuestResponse::Ok
        );
        assert_eq!(
            rpc(
                &mut host,
                5,
                GuestRequest::CloseVirtualDisplay { display_id }
            )
            .await,
            GuestResponse::Ok
        );

        assert_eq!(mock.recorded_fps_limit().await, Some((10, true)));
        assert_eq!(mock.recorded_battery().await, (42, false));
        assert!(mock.recorded_airplane_mode().await);
        assert_eq!(mock.open_virtual_displays().await.len(), 0);

        let _ = rpc(&mut host, 6, GuestRequest::Shutdown).await;
        server_task.await.unwrap().unwrap();
    }
}
