//! Host-side async client for communicating with `cosmodroid-guest-agent` inside Android
//! over `AF_VSOCK` (`virtio-vsock`) or a local Unix socket fallback for host testing.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use cosmodroid_proto::{
    DEFAULT_VSOCK_PORT, Envelope, GuestEvent, GuestRequest, GuestResponse, InstalledAppInfo,
    PROTOCOL_VERSION, PackagePart, Payload, ProtoError, read_frame, write_frame,
};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::UnixStream;
use tokio::time::timeout;
use tokio_vsock::{VsockAddr, VsockStream};

const GUEST_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// Transport endpoint for reaching an Android instance's `cosmodroid-guest-agent`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuestEndpoint {
    /// Production `virtio-vsock` transport (`guest_cid >= 3`, port `5500`).
    Vsock { cid: u32, port: u32 },
    /// Local Unix socket transport (used in tests or mock agent runs).
    UnixSocket(PathBuf),
}

impl GuestEndpoint {
    /// Builds the standard `virtio-vsock` endpoint for a guest CID.
    pub const fn vsock(cid: u32) -> Self {
        Self::Vsock {
            cid,
            port: DEFAULT_VSOCK_PORT,
        }
    }
}

/// Errors produced while connecting to or issuing RPCs against `cosmodroid-guest-agent`.
#[derive(Debug, Error)]
pub enum GuestClientError {
    #[error("timed out connecting to Android guest agent ({0:?})")]
    Timeout(GuestEndpoint),

    #[error("failed to connect to Android guest agent ({endpoint:?}): {source}")]
    Connect {
        endpoint: GuestEndpoint,
        #[source]
        source: std::io::Error,
    },

    #[error("guest-agent wire protocol error: {0}")]
    Proto(#[from] ProtoError),

    #[error("unexpected non-response frame from guest agent")]
    UnexpectedPayload,

    #[error("guest agent returned error ({code}): {message}")]
    RemoteError { code: String, message: String },
}

trait GuestStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> GuestStream for T {}

/// Connected host-side RPC client talking to `cosmodroid-guest-agent`.
pub struct GuestClient {
    stream: Box<dyn GuestStream>,
    next_id: AtomicU64,
}

impl GuestClient {
    /// Connects to the Android guest agent and completes the `PROTOCOL_VERSION` handshake.
    pub async fn connect(endpoint: &GuestEndpoint) -> Result<Self, GuestClientError> {
        let stream: Box<dyn GuestStream> = match endpoint {
            GuestEndpoint::Vsock { cid, port } => {
                let s = timeout(
                    GUEST_CONNECT_TIMEOUT,
                    VsockStream::connect(VsockAddr::new(*cid, *port)),
                )
                .await
                .map_err(|_| GuestClientError::Timeout(endpoint.clone()))?
                .map_err(|source| GuestClientError::Connect {
                    endpoint: endpoint.clone(),
                    source,
                })?;
                Box::new(s)
            }
            GuestEndpoint::UnixSocket(path) => {
                let s = timeout(GUEST_CONNECT_TIMEOUT, UnixStream::connect(path))
                    .await
                    .map_err(|_| GuestClientError::Timeout(endpoint.clone()))?
                    .map_err(|source| GuestClientError::Connect {
                        endpoint: endpoint.clone(),
                        source,
                    })?;
                Box::new(s)
            }
        };

        let mut client = Self {
            stream,
            next_id: AtomicU64::new(1),
        };

        let ack = client
            .call(GuestRequest::Handshake {
                host_version: cosmodroid_core::APP_VERSION.to_string(),
                protocol_version: PROTOCOL_VERSION,
            })
            .await?;

        match ack {
            GuestResponse::HandshakeAck { .. } => Ok(client),
            GuestResponse::Error { code, message } => {
                Err(GuestClientError::RemoteError { code, message })
            }
            _ => Err(GuestClientError::UnexpectedPayload),
        }
    }

    /// Sends a [`GuestRequest`] and invokes `on_event` for every interleaved [`GuestEvent`]
    /// until the correlated [`GuestResponse`] arrives.
    pub async fn call_with_events(
        &mut self,
        request: GuestRequest,
        mut on_event: impl FnMut(GuestEvent),
    ) -> Result<GuestResponse, GuestClientError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        write_frame(
            &mut self.stream,
            &Envelope {
                id,
                payload: Payload::Request(request),
            },
        )
        .await?;

        loop {
            let env = read_frame(&mut self.stream).await?;
            match env.payload {
                Payload::Event(evt) => on_event(evt),
                Payload::Response(resp) if env.id == id => return Ok(resp),
                _ => return Err(GuestClientError::UnexpectedPayload),
            }
        }
    }

    /// Sends a [`GuestRequest`] ignoring interleaved events.
    pub async fn call(&mut self, request: GuestRequest) -> Result<GuestResponse, GuestClientError> {
        self.call_with_events(request, |_| {}).await
    }

    /// Lists installed Android packages inside the VM.
    pub async fn list_installed_apps(
        &mut self,
        include_system: bool,
    ) -> Result<Vec<InstalledAppInfo>, GuestClientError> {
        match self
            .call(GuestRequest::ListInstalledApps { include_system })
            .await?
        {
            GuestResponse::InstalledApps { apps } => Ok(apps),
            GuestResponse::Error { code, message } => {
                Err(GuestClientError::RemoteError { code, message })
            }
            _ => Err(GuestClientError::UnexpectedPayload),
        }
    }

    /// Runs a multi-part Split-APK/OBB install session, forwarding live progress events.
    pub async fn install_package(
        &mut self,
        session_id: String,
        package_name: String,
        parts: Vec<PackagePart>,
        grant_permissions: bool,
        on_event: impl FnMut(GuestEvent),
    ) -> Result<(), GuestClientError> {
        match self
            .call_with_events(
                GuestRequest::InstallPackage {
                    session_id,
                    package_name,
                    parts,
                    grant_permissions,
                },
                on_event,
            )
            .await?
        {
            GuestResponse::Ok => Ok(()),
            GuestResponse::Error { code, message } => {
                Err(GuestClientError::RemoteError { code, message })
            }
            _ => Err(GuestClientError::UnexpectedPayload),
        }
    }
}
