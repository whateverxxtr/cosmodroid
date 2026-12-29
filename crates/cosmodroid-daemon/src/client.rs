//! Reusable async client for communicating with `cosmodroid-daemon` over its Unix socket.
//!
//! Shared by both `cosmodroid-cli` (Phase 1) and the `libcosmic` desktop UI (Phase 2).

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use cosmodroid_proto::{
    DAEMON_PROTOCOL_VERSION, DaemonEnvelope, DaemonEvent, DaemonPayload, DaemonRequest,
    DaemonResponse, ProtoError, read_typed_frame, write_typed_frame,
};
use thiserror::Error;
use tokio::net::UnixStream;

/// Errors raised while communicating with `cosmodroid-daemon`.
#[derive(Debug, Error)]
pub enum ClientError {
    #[error("could not connect to cosmodroid-daemon at {path}: {source}")]
    Connect {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("daemon IPC protocol error: {0}")]
    Proto(#[from] ProtoError),

    #[error("unexpected non-response payload from daemon")]
    UnexpectedPayload,

    #[error("daemon returned error ({code}): {message}")]
    RemoteError { code: String, message: String },
}

/// Connected IPC client speaking `cosmodroid-proto::daemon` over a Unix domain socket.
pub struct DaemonClient {
    stream: UnixStream,
    next_id: AtomicU64,
    daemon_version: String,
}

impl DaemonClient {
    /// Connects to the daemon Unix socket and completes the protocol handshake.
    pub async fn connect(socket_path: &Path, client_name: &str) -> Result<Self, ClientError> {
        let stream =
            UnixStream::connect(socket_path)
                .await
                .map_err(|source| ClientError::Connect {
                    path: socket_path.display().to_string(),
                    source,
                })?;

        let mut client = Self {
            stream,
            next_id: AtomicU64::new(1),
            daemon_version: String::new(),
        };

        let ack = client
            .call(DaemonRequest::Handshake {
                client_name: client_name.to_string(),
                protocol_version: DAEMON_PROTOCOL_VERSION,
            })
            .await?;

        match ack {
            DaemonResponse::HandshakeAck { daemon_version, .. } => {
                client.daemon_version = daemon_version;
                Ok(client)
            }
            DaemonResponse::Error { code, message } => {
                Err(ClientError::RemoteError { code, message })
            }
            _ => Err(ClientError::UnexpectedPayload),
        }
    }

    /// Returns the semantic version reported by the connected `cosmodroid-daemon`.
    pub fn daemon_version(&self) -> &str {
        &self.daemon_version
    }

    /// Sends a single [`DaemonRequest`] and awaits its correlated [`DaemonResponse`].
    pub async fn call(&mut self, request: DaemonRequest) -> Result<DaemonResponse, ClientError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let envelope = DaemonEnvelope {
            id,
            payload: DaemonPayload::Request(request),
        };
        write_typed_frame(&mut self.stream, &envelope).await?;

        loop {
            let reply: DaemonEnvelope = read_typed_frame(&mut self.stream).await?;
            match reply.payload {
                DaemonPayload::Response(resp) if reply.id == id => return Ok(resp),
                DaemonPayload::Event(_) => {
                    // Ignore out-of-band events on a request/response turn
                }
                _ => return Err(ClientError::UnexpectedPayload),
            }
        }
    }

    /// Transitions this connection into live event-streaming mode (`DaemonRequest::SubscribeEvents`).
    pub async fn subscribe_events(&mut self) -> Result<(), ClientError> {
        match self.call(DaemonRequest::SubscribeEvents).await? {
            DaemonResponse::Ok => Ok(()),
            DaemonResponse::Error { code, message } => {
                Err(ClientError::RemoteError { code, message })
            }
            _ => Err(ClientError::UnexpectedPayload),
        }
    }

    /// Reads the next unsolicited [`DaemonEvent`] after calling [`Self::subscribe_events`].
    ///
    /// Returns `Ok(None)` when the daemon closes the stream cleanly.
    pub async fn next_event(&mut self) -> Result<Option<DaemonEvent>, ClientError> {
        loop {
            match read_typed_frame::<_, DaemonEnvelope>(&mut self.stream).await {
                Ok(env) => {
                    if let DaemonPayload::Event(evt) = env.payload {
                        return Ok(Some(evt));
                    }
                }
                Err(ProtoError::Io(err)) if err.kind() == std::io::ErrorKind::UnexpectedEof => {
                    return Ok(None);
                }
                Err(err) => return Err(ClientError::Proto(err)),
            }
        }
    }
}
