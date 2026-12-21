//! Async `QMP` (QEMU Machine Protocol) JSON client over Unix domain sockets.
//!
//! Handles the initial `QMP` greeting and `qmp_capabilities` handshake, filters unsolicited
//! asynchronous `QMP` events while awaiting replies, and exposes typed VM lifecycle commands
//! (`query-status`, `stop`, `cont`, `system_powerdown`, `quit`).

use std::path::Path;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::time::timeout;
use tracing::debug;

/// Default timeout for individual `QMP` round-trips.
pub const DEFAULT_QMP_TIMEOUT: Duration = Duration::from_secs(5);

/// Errors returned while speaking `QMP` to a running QEMU process.
#[derive(Debug, Error)]
pub enum QmpError {
    #[error("QMP I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("QMP JSON parse error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("QMP request timed out")]
    Timeout,

    #[error("QMP connection closed unexpectedly")]
    Disconnected,

    #[error("QMP protocol error: {0}")]
    Protocol(String),

    #[error("QEMU returned error ({class}): {desc}")]
    CommandFailed { class: String, desc: String },
}

/// Subset of QEMU `query-status` response fields needed for lifecycle tracking.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct QmpStatus {
    pub running: bool,
    pub status: String,
}

/// Connected `QMP` client bound to a QEMU control socket.
pub struct QmpClient {
    reader: BufReader<tokio::net::unix::OwnedReadHalf>,
    writer: tokio::net::unix::OwnedWriteHalf,
}

impl QmpClient {
    /// Connects to a QEMU `QMP` Unix socket and completes the capability handshake.
    pub async fn connect(socket_path: &Path) -> Result<Self, QmpError> {
        let stream = timeout(DEFAULT_QMP_TIMEOUT, UnixStream::connect(socket_path))
            .await
            .map_err(|_| QmpError::Timeout)??;
        let (read_half, write_half) = stream.into_split();

        let mut client = Self {
            reader: BufReader::new(read_half),
            writer: write_half,
        };

        // 1. Read mandatory QMP greeting banner: {"QMP": {"version": ..., "capabilities": [...]}}
        let greeting = client.read_json_line().await?;
        if greeting.get("QMP").is_none() {
            return Err(QmpError::Protocol(format!(
                "expected QMP greeting object, got: {greeting}"
            )));
        }

        // 2. Negotiate capabilities to enter command mode
        let _ = client.execute("qmp_capabilities", None).await?;
        Ok(client)
    }

    /// Executes a `QMP` command and returns its `"return"` JSON value.
    pub async fn execute(
        &mut self,
        command: &str,
        arguments: Option<Value>,
    ) -> Result<Value, QmpError> {
        let mut req = json!({ "execute": command });
        if let Some(args) = arguments {
            req["arguments"] = args;
        }

        let mut encoded = serde_json::to_string(&req)?;
        encoded.push('\n');

        timeout(DEFAULT_QMP_TIMEOUT, async {
            self.writer.write_all(encoded.as_bytes()).await?;
            self.writer.flush().await
        })
        .await
        .map_err(|_| QmpError::Timeout)??;

        // Read JSON lines, skipping asynchronous QMP events until we see "return" or "error"
        loop {
            let msg = self.read_json_line().await?;
            if let Some(event) = msg.get("event") {
                debug!(%event, "ignoring async QMP event while awaiting command response");
                continue;
            }
            if let Some(ret) = msg.get("return") {
                return Ok(ret.clone());
            }
            if let Some(err) = msg.get("error") {
                let class = err
                    .get("class")
                    .and_then(Value::as_str)
                    .unwrap_or("GenericError")
                    .to_string();
                let desc = err
                    .get("desc")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown QMP error")
                    .to_string();
                return Err(QmpError::CommandFailed { class, desc });
            }
            return Err(QmpError::Protocol(format!("unexpected QMP reply: {msg}")));
        }
    }

    /// Queries the current VM run state (`running`, `paused`, `shutdown`, etc.).
    pub async fn query_status(&mut self) -> Result<QmpStatus, QmpError> {
        let val = self.execute("query-status", None).await?;
        Ok(serde_json::from_value(val)?)
    }

    /// Pauses VM vCPU execution (used by Eco-Mode).
    pub async fn pause(&mut self) -> Result<(), QmpError> {
        let _ = self.execute("stop", None).await?;
        Ok(())
    }

    /// Resumes paused VM vCPU execution.
    pub async fn resume(&mut self) -> Result<(), QmpError> {
        let _ = self.execute("cont", None).await?;
        Ok(())
    }

    /// Sends a graceful ACPI power-button event so Android shuts down cleanly.
    pub async fn system_powerdown(&mut self) -> Result<(), QmpError> {
        let _ = self.execute("system_powerdown", None).await?;
        Ok(())
    }

    /// Immediately terminates the QEMU process.
    pub async fn quit(&mut self) -> Result<(), QmpError> {
        let _ = self.execute("quit", None).await?;
        Ok(())
    }

    async fn read_json_line(&mut self) -> Result<Value, QmpError> {
        let mut line = String::new();
        let bytes = timeout(DEFAULT_QMP_TIMEOUT, self.reader.read_line(&mut line))
            .await
            .map_err(|_| QmpError::Timeout)??;
        if bytes == 0 {
            return Err(QmpError::Disconnected);
        }
        Ok(serde_json::from_str(&line)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::UnixListener;
    use uuid::Uuid;

    #[tokio::test]
    async fn qmp_client_handshakes_skips_events_and_controls_lifecycle() {
        let sock_path =
            std::env::temp_dir().join(format!("cosmodroid-qmp-{}.sock", Uuid::new_v4()));
        let listener = UnixListener::bind(&sock_path).unwrap();

        let mock_server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);

            write_half
                .write_all(b"{\"QMP\":{\"version\":{\"qemu\":{\"major\":9,\"minor\":2,\"micro\":0}},\"capabilities\":[]}}\n")
                .await
                .unwrap();

            let mut running = true;
            let mut line = String::new();
            while reader.read_line(&mut line).await.unwrap() > 0 {
                let cmd: Value = serde_json::from_str(&line).unwrap();
                line.clear();

                let name = cmd["execute"].as_str().unwrap();
                match name {
                    "qmp_capabilities" => {
                        write_half.write_all(b"{\"return\":{}}\n").await.unwrap();
                    }
                    "query-status" => {
                        // Emit an unsolicited async event right before the real reply
                        write_half
                            .write_all(b"{\"event\":\"RTC_CHANGE\",\"data\":{\"offset\":0}}\n")
                            .await
                            .unwrap();
                        let status = if running { "running" } else { "paused" };
                        let reply = json!({ "return": { "running": running, "status": status } });
                        write_half
                            .write_all(format!("{reply}\n").as_bytes())
                            .await
                            .unwrap();
                    }
                    "stop" => {
                        running = false;
                        write_half.write_all(b"{\"return\":{}}\n").await.unwrap();
                    }
                    "cont" => {
                        running = true;
                        write_half.write_all(b"{\"return\":{}}\n").await.unwrap();
                    }
                    "quit" => {
                        write_half.write_all(b"{\"return\":{}}\n").await.unwrap();
                        break;
                    }
                    _ => {
                        write_half
                            .write_all(b"{\"error\":{\"class\":\"CommandNotFound\",\"desc\":\"unknown\"}}\n")
                            .await
                            .unwrap();
                    }
                }
            }
        });

        let mut client = QmpClient::connect(&sock_path).await.unwrap();
        let initial = client.query_status().await.unwrap();
        assert!(initial.running);
        assert_eq!(initial.status, "running");

        client.pause().await.unwrap();
        let paused = client.query_status().await.unwrap();
        assert!(!paused.running);
        assert_eq!(paused.status, "paused");

        client.resume().await.unwrap();
        let resumed = client.query_status().await.unwrap();
        assert!(resumed.running);

        client.quit().await.unwrap();
        mock_server.await.unwrap();
        let _ = std::fs::remove_file(&sock_path);
    }
}
