//! Length-prefixed `MessagePack` async framing over any `AsyncRead` / `AsyncWrite` stream
//! (`virtio-vsock`, Unix domain sockets, or in-memory duplex channels for tests).

use serde::Serialize;
use serde::de::DeserializeOwned;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::messages::Envelope;

/// Maximum permitted payload size per RPC frame (16 MiB).
pub const MAX_FRAME_SIZE: usize = 16 * 1024 * 1024;

/// Errors raised while encoding, decoding, or transmitting RPC frames.
#[derive(Debug, Error)]
pub enum ProtoError {
    /// Underlying socket / transport I/O error.
    #[error("transport I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// `MessagePack` serialization failed.
    #[error("failed to encode `MessagePack` frame: {0}")]
    Encode(#[from] rmp_serde::encode::Error),

    /// `MessagePack` deserialization failed.
    #[error("failed to decode `MessagePack` frame: {0}")]
    Decode(#[from] rmp_serde::decode::Error),

    /// Incoming or outgoing frame exceeds `MAX_FRAME_SIZE`.
    #[error("frame size {size} exceeds maximum allowed {MAX_FRAME_SIZE} bytes")]
    FrameTooLarge { size: usize },
}

/// Serializes and writes any `Serialize` message as a length-prefixed `MessagePack` frame.
pub async fn write_typed_frame<W, T>(writer: &mut W, message: &T) -> Result<(), ProtoError>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let payload = rmp_serde::to_vec_named(message)?;
    if payload.len() > MAX_FRAME_SIZE {
        return Err(ProtoError::FrameTooLarge {
            size: payload.len(),
        });
    }

    let len = u32::try_from(payload.len()).map_err(|_| ProtoError::FrameTooLarge {
        size: payload.len(),
    })?;

    writer.write_all(&len.to_be_bytes()).await?;
    writer.write_all(&payload).await?;
    writer.flush().await?;
    Ok(())
}

/// Reads and deserializes any `DeserializeOwned` length-prefixed `MessagePack` frame.
pub async fn read_typed_frame<R, T>(reader: &mut R) -> Result<T, ProtoError>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf).await?;
    let size = u32::from_be_bytes(len_buf) as usize;

    if size > MAX_FRAME_SIZE {
        return Err(ProtoError::FrameTooLarge { size });
    }

    let mut payload = vec![0u8; size];
    reader.read_exact(&mut payload).await?;
    let message = rmp_serde::from_slice(&payload)?;
    Ok(message)
}

/// Serializes and writes a single length-prefixed `MessagePack` guest-agent envelope.
pub async fn write_frame<W>(writer: &mut W, envelope: &Envelope) -> Result<(), ProtoError>
where
    W: AsyncWrite + Unpin,
{
    write_typed_frame(writer, envelope).await
}

/// Reads and deserializes a single length-prefixed `MessagePack` guest-agent envelope.
pub async fn read_frame<R>(reader: &mut R) -> Result<Envelope, ProtoError>
where
    R: AsyncRead + Unpin,
{
    read_typed_frame(reader).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PROTOCOL_VERSION;
    use crate::messages::{GuestRequest, Payload};

    #[tokio::test]
    async fn round_trip_messagepack_frame_over_duplex() {
        let (mut client, mut server) = tokio::io::duplex(4096);

        let outbound = Envelope {
            id: 42,
            payload: Payload::Request(GuestRequest::Handshake {
                host_version: "0.1.0".into(),
                protocol_version: PROTOCOL_VERSION,
            }),
        };

        write_frame(&mut client, &outbound).await.unwrap();
        let inbound = read_frame(&mut server).await.unwrap();

        assert_eq!(outbound, inbound);
    }

    #[tokio::test]
    async fn rejects_oversized_incoming_frame() {
        let (mut client, mut server) = tokio::io::duplex(64);
        let bogus_len = u32::try_from(MAX_FRAME_SIZE + 1).unwrap();
        client.write_all(&bogus_len.to_be_bytes()).await.unwrap();

        let err = read_frame(&mut server).await.unwrap_err();
        assert!(matches!(err, ProtoError::FrameTooLarge { .. }));
    }
}
