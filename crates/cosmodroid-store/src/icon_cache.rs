//! Safe, size-bounded app icon downloader and local disk cache for COSMIC Store cards
//! and `.desktop` launcher shortcuts.

use std::path::{Path, PathBuf};

use futures_util::StreamExt;
use reqwest::Client;
use tokio::fs;
use tokio::io::AsyncWriteExt;

use crate::StoreError;

/// Maximum allowed size of a single cached application icon (2 MiB).
pub const MAX_ICON_BYTES: usize = 2 * 1024 * 1024;

/// Caches downloaded Android app icons under `<store_cache_dir>/icons/`.
#[derive(Debug, Clone)]
pub struct IconCache {
    icons_dir: PathBuf,
    http: Client,
}

impl IconCache {
    /// Creates an [`IconCache`] rooted under `store_cache_dir/icons`.
    pub fn in_store_cache(store_cache_dir: &Path) -> Result<Self, StoreError> {
        let http = Client::builder()
            .user_agent(format!("CosmoDroid/{}", cosmodroid_core::APP_VERSION))
            .build()
            .map_err(|err| StoreError::Transport(err.to_string()))?;
        Ok(Self {
            icons_dir: store_cache_dir.join("icons"),
            http,
        })
    }

    /// Returns an already cached icon path on disk if present.
    pub fn existing_icon_path(&self, package_name: &str) -> Option<PathBuf> {
        let safe = sanitize_pkg_filename(package_name);
        for ext in ["png", "webp", "jpg", "svg"] {
            let candidate = self.icons_dir.join(format!("{safe}.{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        None
    }

    /// Downloads and caches the icon for `package_name` if not already present locally.
    pub async fn ensure_icon(
        &self,
        package_name: &str,
        icon_url: &str,
    ) -> Result<PathBuf, StoreError> {
        if let Some(existing) = self.existing_icon_path(package_name) {
            return Ok(existing);
        }
        if icon_url.trim().is_empty() {
            return Err(StoreError::InvalidBundle("empty icon URL".into()));
        }

        fs::create_dir_all(&self.icons_dir).await.map_err(|err| {
            StoreError::Io(format!(
                "failed creating icons dir {}: {err}",
                self.icons_dir.display()
            ))
        })?;

        let resp = self
            .http
            .get(icon_url)
            .send()
            .await
            .map_err(|err| StoreError::Transport(format!("icon download failed: {err}")))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(StoreError::Transport(format!(
                "icon URL returned HTTP {status}"
            )));
        }

        let ext = detect_image_extension(
            resp.headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            icon_url,
        );
        let safe = sanitize_pkg_filename(package_name);
        let final_path = self.icons_dir.join(format!("{safe}.{ext}"));
        let tmp_path = self.icons_dir.join(format!("{safe}.{ext}.part"));

        let mut file = fs::File::create(&tmp_path).await.map_err(|err| {
            StoreError::Io(format!("failed creating {}: {err}", tmp_path.display()))
        })?;
        let mut total = 0usize;
        let mut stream = resp.bytes_stream();

        while let Some(chunk_res) = stream.next().await {
            let chunk = chunk_res
                .map_err(|err| StoreError::Transport(format!("icon stream error: {err}")))?;
            total = total.saturating_add(chunk.len());
            if total > MAX_ICON_BYTES {
                let _ = fs::remove_file(&tmp_path).await;
                return Err(StoreError::InvalidBundle(format!(
                    "icon exceeds maximum allowed size ({MAX_ICON_BYTES} bytes)"
                )));
            }
            file.write_all(&chunk).await.map_err(|err| {
                StoreError::Io(format!("failed writing {}: {err}", tmp_path.display()))
            })?;
        }
        file.flush().await.map_err(|err| {
            StoreError::Io(format!("failed flushing {}: {err}", tmp_path.display()))
        })?;

        fs::rename(&tmp_path, &final_path).await.map_err(|err| {
            StoreError::Io(format!("failed moving {}: {err}", final_path.display()))
        })?;
        Ok(final_path)
    }
}

fn detect_image_extension(content_type: Option<&str>, url: &str) -> &'static str {
    if let Some(ct) = content_type {
        let lower = ct.to_ascii_lowercase();
        if lower.contains("webp") {
            return "webp";
        }
        if lower.contains("jpeg") || lower.contains("jpg") {
            return "jpg";
        }
        if lower.contains("svg") {
            return "svg";
        }
        if lower.contains("png") {
            return "png";
        }
    }
    let clean_url = url.split('?').next().unwrap_or(url);
    let ext = Path::new(clean_url)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    if ext.eq_ignore_ascii_case("webp") {
        "webp"
    } else if ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg") {
        "jpg"
    } else if ext.eq_ignore_ascii_case("svg") {
        "svg"
    } else {
        "png"
    }
}

fn sanitize_pkg_filename(package_name: &str) -> String {
    package_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use uuid::Uuid;

    #[tokio::test]
    async fn downloads_and_caches_app_icon_locally() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let png_bytes = b"\x89PNG\r\n\x1a\nfake-icon-data".to_vec();
        let payload = png_bytes.clone();

        tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = vec![0u8; 1024];
                let _ = sock.read(&mut buf).await;
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                );
                let _ = sock.write_all(head.as_bytes()).await;
                let _ = sock.write_all(&payload).await;
            }
        });

        let root = std::env::temp_dir().join(format!("cd-icon-{}", Uuid::new_v4()));
        let cache = IconCache::in_store_cache(&root).unwrap();
        let url = format!("http://{addr}/vlc.png");

        let path = cache.ensure_icon("org.videolan.vlc", &url).await.unwrap();
        assert!(path.is_file());
        assert_eq!(fs::read(&path).await.unwrap(), png_bytes);
        // Second lookup returns cached file directly without hitting HTTP again
        assert_eq!(cache.existing_icon_path("org.videolan.vlc"), Some(path));

        let _ = fs::remove_dir_all(&root).await;
    }
}
