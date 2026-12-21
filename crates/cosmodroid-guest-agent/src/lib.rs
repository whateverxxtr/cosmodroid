//! Lightweight Rust RPC handler designed to run inside the Android guest VM over
//! `virtio-vsock` (Phase 3 target). Currently testable locally over Unix domain sockets
//! or in-memory duplex streams.

use cosmodroid_proto::{
    Envelope, GuestRequest, GuestResponse, PROTOCOL_VERSION, Payload, ProtoError, read_frame,
    write_frame,
};
use tokio::io::{AsyncRead, AsyncWrite};
use tracing::{debug, info};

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
            agent_version: env!("CARGO_PKG_VERSION").into(),
            android_api_level: 35,
            android_abi: "x86_64".into(),
        }
    }
}

/// Evaluates a single `GuestRequest` and produces the corresponding `GuestResponse`.
pub fn handle_request(identity: &AgentIdentity, request: &GuestRequest) -> GuestResponse {
    match request {
        GuestRequest::Handshake {
            host_version,
            protocol_version,
        } => {
            info!(
                host_version,
                protocol_version, "guest agent received handshake"
            );
            if *protocol_version != PROTOCOL_VERSION {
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
        GuestRequest::Ping { timestamp_ms } => {
            debug!(timestamp_ms, "guest agent ping");
            GuestResponse::Pong {
                echo_timestamp_ms: *timestamp_ms,
            }
        }
        GuestRequest::Shutdown => GuestResponse::Ok,
        other => GuestResponse::Error {
            code: "not_implemented".into(),
            message: format!("request {other:?} will be implemented in Phase 3 inside Android"),
        },
    }
}

/// Serves framed `MessagePack` RPC requests on a single connection stream until EOF or `Shutdown`.
pub async fn serve_connection<S>(mut stream: S, identity: &AgentIdentity) -> Result<(), ProtoError>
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
            let response = handle_request(identity, &req);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn guest_agent_completes_handshake_and_ping_over_duplex() {
        let (mut host, guest) = tokio::io::duplex(4096);
        let identity = AgentIdentity::default();

        let server_task = tokio::spawn(async move { serve_connection(guest, &identity).await });

        write_frame(
            &mut host,
            &Envelope {
                id: 1,
                payload: Payload::Request(GuestRequest::Handshake {
                    host_version: "0.1.0".into(),
                    protocol_version: PROTOCOL_VERSION,
                }),
            },
        )
        .await
        .unwrap();

        let ack = read_frame(&mut host).await.unwrap();
        assert_eq!(ack.id, 1);
        assert!(matches!(
            ack.payload,
            Payload::Response(GuestResponse::HandshakeAck {
                protocol_version: PROTOCOL_VERSION,
                ..
            })
        ));

        write_frame(
            &mut host,
            &Envelope {
                id: 2,
                payload: Payload::Request(GuestRequest::Ping { timestamp_ms: 1234 }),
            },
        )
        .await
        .unwrap();

        let pong = read_frame(&mut host).await.unwrap();
        assert_eq!(
            pong.payload,
            Payload::Response(GuestResponse::Pong {
                echo_timestamp_ms: 1234
            })
        );

        write_frame(
            &mut host,
            &Envelope {
                id: 3,
                payload: Payload::Request(GuestRequest::Shutdown),
            },
        )
        .await
        .unwrap();
        let _ = read_frame(&mut host).await.unwrap();
        server_task.await.unwrap().unwrap();
    }
}
