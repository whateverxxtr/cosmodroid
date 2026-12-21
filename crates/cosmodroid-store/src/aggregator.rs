//! Multi-source store aggregator, metadata cache, and verified asset downloader.
//!
//! Coordinates concurrent search across [`GooglePlayProvider`] and [`FDroidProvider`],
//! deduplicates listings by Android package ID, resolves downloads with automatic fallback,
//! and streams verified `.apk` / `.obb` assets into a local staging directory.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cosmodroid_core::AndroidAbi;
use futures_util::{StreamExt, future::join_all};
use reqwest::Client;
use sha2::{Digest, Sha256};
use tokio::fs;
use tokio::io::AsyncWriteExt;
use tracing::{debug, warn};

use crate::fdroid::FDroidProvider;
use crate::google_play::GooglePlayProvider;
use crate::{AppStoreProvider, DownloadAsset, StoreAppDetails, StoreError, StoreSource};

/// Progress update emitted while streaming a package asset from an upstream store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetDownloadProgress {
    pub filename: String,
    pub asset_index: usize,
    pub asset_count: usize,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
}

/// Multi-source store engine merging Google Play and F-Droid providers.
#[derive(Clone)]
pub struct StoreAggregator {
    providers: Vec<Arc<dyn AppStoreProvider>>,
    http: Client,
    cache_dir: Option<PathBuf>,
}

impl std::fmt::Debug for StoreAggregator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let sources: Vec<StoreSource> = self.providers.iter().map(|p| p.source()).collect();
        f.debug_struct("StoreAggregator")
            .field("sources", &sources)
            .field("cache_dir", &self.cache_dir)
            .finish_non_exhaustive()
    }
}

impl StoreAggregator {
    /// Creates an aggregator with default [`GooglePlayProvider`] and [`FDroidProvider`].
    pub fn with_default_providers(cache_dir: Option<PathBuf>) -> Result<Self, StoreError> {
        let play = Arc::new(GooglePlayProvider::new()?);
        let fdroid = Arc::new(FDroidProvider::new()?);
        Self::new(vec![play, fdroid], cache_dir)
    }

    /// Creates an aggregator from an explicit provider list (useful for custom mirrors or tests).
    pub fn new(
        providers: Vec<Arc<dyn AppStoreProvider>>,
        cache_dir: Option<PathBuf>,
    ) -> Result<Self, StoreError> {
        let http = Client::builder()
            .user_agent(concat!("CosmoDroid/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|err| StoreError::Transport(err.to_string()))?;
        Ok(Self {
            providers,
            http,
            cache_dir,
        })
    }

    /// Searches all configured providers concurrently, merging and deduplicating results.
    ///
    /// Partial provider failures are logged and tolerated as long as at least one provider
    /// succeeds (or returns an empty list cleanly).
    pub async fn search(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<StoreAppDetails>, StoreError> {
        if query.trim().is_empty() || limit == 0 {
            return Ok(Vec::new());
        }

        let futures = self.providers.iter().map(|provider| {
            let p = Arc::clone(provider);
            let q = query.to_string();
            async move {
                let source = p.source();
                (source, p.search(&q, limit).await)
            }
        });

        let outcomes = join_all(futures).await;
        let mut merged: BTreeMap<String, StoreAppDetails> = BTreeMap::new();
        let mut any_success = false;
        let mut last_error: Option<StoreError> = None;

        for (source, outcome) in outcomes {
            match outcome {
                Ok(items) => {
                    any_success = true;
                    for item in items {
                        merge_listing(&mut merged, item);
                    }
                }
                Err(err) => {
                    warn!(?source, error = %err, "store provider search failed");
                    last_error = Some(err);
                }
            }
        }

        if !any_success && let Some(err) = last_error {
            return Err(err);
        }

        let mut results: Vec<StoreAppDetails> = merged.into_values().collect();
        let query_lower = query.to_ascii_lowercase();
        results.sort_by(|a, b| {
            let a_exact = a.title.to_ascii_lowercase().contains(&query_lower)
                || a.package_name.to_ascii_lowercase().contains(&query_lower);
            let b_exact = b.title.to_ascii_lowercase().contains(&query_lower)
                || b.package_name.to_ascii_lowercase().contains(&query_lower);
            b_exact.cmp(&a_exact).then_with(|| {
                a.title
                    .to_ascii_lowercase()
                    .cmp(&b.title.to_ascii_lowercase())
            })
        });
        results.truncate(limit);

        self.cache_search_snapshot(query, &results).await;
        Ok(results)
    }

    /// Fetches rich metadata for `package_name` from the preferred source or across providers.
    pub async fn details(
        &self,
        package_name: &str,
        preferred_source: Option<StoreSource>,
    ) -> Result<StoreAppDetails, StoreError> {
        let mut last_err = None;
        for provider in self.ordered_providers(preferred_source) {
            match provider.details(package_name).await {
                Ok(detail) => return Ok(detail),
                Err(err) => last_err = Some(err),
            }
        }
        Err(last_err.unwrap_or_else(|| StoreError::NotFound(package_name.to_string())))
    }

    /// Resolves downloadable `.apk` / `.obb` assets for `package_name`, trying the requested
    /// source first (or trying all providers when `preferred_source` is `None`).
    pub async fn resolve_download(
        &self,
        package_name: &str,
        preferred_source: Option<StoreSource>,
        preferred_abi: AndroidAbi,
    ) -> Result<(StoreSource, Vec<DownloadAsset>), StoreError> {
        let mut last_err = None;
        for provider in self.ordered_providers(preferred_source) {
            let source = provider.source();
            match provider.resolve_download(package_name, preferred_abi).await {
                Ok(assets) if !assets.is_empty() => return Ok((source, assets)),
                Ok(_) => {
                    last_err = Some(StoreError::NotFound(format!(
                        "{package_name} has no downloadable assets on {source:?}"
                    )));
                }
                Err(err) => {
                    debug!(?source, package = package_name, error = %err, "provider download resolution failed");
                    last_err = Some(err);
                }
            }
        }
        Err(last_err.unwrap_or_else(|| StoreError::NotFound(package_name.to_string())))
    }

    /// Downloads every [`DownloadAsset`] into `staging_dir` atomically, verifying `SHA-256`
    /// whenever the store provider supplies a hex digest.
    pub async fn download_assets_to_staging<F>(
        &self,
        assets: &[DownloadAsset],
        staging_dir: &Path,
        mut on_progress: F,
    ) -> Result<Vec<PathBuf>, StoreError>
    where
        F: FnMut(AssetDownloadProgress) + Send,
    {
        fs::create_dir_all(staging_dir).await.map_err(|err| {
            StoreError::Io(format!(
                "failed creating staging dir {}: {err}",
                staging_dir.display()
            ))
        })?;

        let total_assets = assets.len();
        let mut staged = Vec::with_capacity(total_assets);

        for (index, asset) in assets.iter().enumerate() {
            let path = self
                .download_single_asset(asset, index, total_assets, staging_dir, &mut on_progress)
                .await?;
            staged.push(path);
        }

        Ok(staged)
    }

    async fn download_single_asset<F>(
        &self,
        asset: &DownloadAsset,
        asset_index: usize,
        asset_count: usize,
        staging_dir: &Path,
        on_progress: &mut F,
    ) -> Result<PathBuf, StoreError>
    where
        F: FnMut(AssetDownloadProgress) + Send,
    {
        let safe_name = sanitize_asset_filename(&asset.filename);
        let final_path = staging_dir.join(&safe_name);
        let part_path = staging_dir.join(format!("{safe_name}.part"));

        let resp = self.http.get(&asset.url).send().await.map_err(|err| {
            StoreError::Transport(format!("failed downloading {}: {err}", asset.url))
        })?;
        let status = resp.status();
        if !status.is_success() {
            return Err(StoreError::Transport(format!(
                "download {} returned HTTP {status}",
                asset.url
            )));
        }

        let total_bytes = resp.content_length().unwrap_or(asset.size_bytes);
        let mut file = fs::File::create(&part_path).await.map_err(|err| {
            StoreError::Io(format!("failed creating {}: {err}", part_path.display()))
        })?;

        let mut hasher = Sha256::new();
        let mut downloaded = 0u64;
        let mut stream = resp.bytes_stream();

        while let Some(chunk_res) = stream.next().await {
            let chunk = chunk_res.map_err(|err| {
                StoreError::Transport(format!("stream read error for {}: {err}", asset.filename))
            })?;
            file.write_all(&chunk).await.map_err(|err| {
                StoreError::Io(format!("failed writing {}: {err}", part_path.display()))
            })?;
            hasher.update(&chunk);
            downloaded = downloaded.saturating_add(chunk.len() as u64);

            on_progress(AssetDownloadProgress {
                filename: safe_name.clone(),
                asset_index,
                asset_count,
                downloaded_bytes: downloaded,
                total_bytes: total_bytes.max(downloaded),
            });
        }
        file.flush().await.map_err(|err| {
            StoreError::Io(format!("failed flushing {}: {err}", part_path.display()))
        })?;

        if let Some(expected) = asset
            .sha256
            .as_deref()
            .filter(|s| s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit()))
        {
            let actual = hex::encode(hasher.finalize());
            if !actual.eq_ignore_ascii_case(expected) {
                let _ = fs::remove_file(&part_path).await;
                return Err(StoreError::ChecksumMismatch {
                    filename: safe_name,
                    expected: expected.to_ascii_lowercase(),
                    actual,
                });
            }
        }

        fs::rename(&part_path, &final_path).await.map_err(|err| {
            StoreError::Io(format!(
                "failed moving staged asset {}: {err}",
                final_path.display()
            ))
        })?;

        Ok(final_path)
    }

    fn ordered_providers(
        &self,
        preferred_source: Option<StoreSource>,
    ) -> Vec<Arc<dyn AppStoreProvider>> {
        match preferred_source {
            Some(target) => self
                .providers
                .iter()
                .filter(|p| p.source() == target)
                .cloned()
                .collect(),
            None => self.providers.clone(),
        }
    }

    async fn cache_search_snapshot(&self, query: &str, items: &[StoreAppDetails]) {
        let Some(dir) = &self.cache_dir else {
            return;
        };
        if fs::create_dir_all(dir).await.is_err() {
            return;
        }
        let digest = hex::encode(Sha256::digest(query.trim().to_ascii_lowercase().as_bytes()));
        let path = dir.join(format!("search-{}.json", &digest[..16]));
        if let Ok(json) = serde_json::to_vec_pretty(items) {
            let _ = fs::write(path, json).await;
        }
    }
}

fn merge_listing(map: &mut BTreeMap<String, StoreAppDetails>, incoming: StoreAppDetails) {
    match map.get_mut(&incoming.package_name) {
        None => {
            map.insert(incoming.package_name.clone(), incoming);
        }
        Some(existing) => {
            // Keep F-Droid as preferred open-source download source if available, while merging
            // richer ratings/icons/summaries from Google Play.
            if existing.rating.is_none() && incoming.rating.is_some() {
                existing.rating = incoming.rating;
            }
            if existing.icon_url.is_none() && incoming.icon_url.is_some() {
                existing.icon_url = incoming.icon_url;
            }
            if existing.summary.is_empty() && !incoming.summary.is_empty() {
                existing.summary = incoming.summary;
            }
            if incoming.source == StoreSource::FDroid {
                existing.source = StoreSource::FDroid;
            }
        }
    }
}

fn sanitize_asset_filename(name: &str) -> String {
    let base = Path::new(name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("package.apk");
    base.chars()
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
    use crate::fdroid::{FDroidConfig, FDroidProvider};
    use crate::google_play::{GooglePlayConfig, GooglePlayProvider};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use uuid::Uuid;

    async fn spawn_mock_repo_server(apk_bytes: Vec<u8>, sha256_hex: String) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        tokio::spawn(async move {
            for _ in 0..8 {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or_default();

                if first_line.contains("/api/search_apps") {
                    let body = r#"{"apps":[{"name":"VLC","summary":"Media player","icon":null,"url":"https://f-droid.org/en/packages/org.videolan.vlc/"}]}"#;
                    write_reply(&mut socket, "200 OK", "application/json", body.as_bytes()).await;
                } else if first_line.contains("/api/v1/packages/org.videolan.vlc") {
                    let body = format!(
                        r#"{{"packageName":"org.videolan.vlc","suggestedVersionCode":100,"packages":[{{"versionName":"3.5","versionCode":100,"size":{},"hash":"{sha256_hex}"}}]}}"#,
                        apk_bytes.len()
                    );
                    write_reply(&mut socket, "200 OK", "application/json", body.as_bytes()).await;
                } else if first_line.contains("/repo/org.videolan.vlc_100.apk") {
                    write_reply(
                        &mut socket,
                        "200 OK",
                        "application/vnd.android.package-archive",
                        &apk_bytes,
                    )
                    .await;
                } else {
                    write_reply(&mut socket, "404 Not Found", "text/plain", b"not found").await;
                }
            }
        });

        format!("http://{addr}")
    }

    async fn write_reply(
        socket: &mut tokio::net::TcpStream,
        status: &str,
        content_type: &str,
        body: &[u8],
    ) {
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = socket.write_all(head.as_bytes()).await;
        let _ = socket.write_all(body).await;
    }

    #[tokio::test]
    async fn aggregates_sources_falls_back_to_fdroid_and_verifies_sha256() {
        let payload = b"synthetic-apk-binary-content".to_vec();
        let digest = hex::encode(Sha256::digest(&payload));
        let base = spawn_mock_repo_server(payload.clone(), digest).await;

        // Play provider has no auth/dispenser, so download resolution should cleanly fall back to F-Droid.
        let play = Arc::new(
            GooglePlayProvider::with_config(
                GooglePlayConfig {
                    web_base_url: base.clone(),
                    fdfe_base_url: format!("{base}/fdfe"),
                    dispenser_url: None,
                    ..GooglePlayConfig::default()
                },
                None,
            )
            .unwrap(),
        );
        let fdroid = Arc::new(
            FDroidProvider::with_config(FDroidConfig {
                search_base_url: base.clone(),
                api_base_url: format!("{base}/api/v1"),
                repo_base_url: format!("{base}/repo"),
            })
            .unwrap(),
        );

        let root = std::env::temp_dir().join(format!("cd-agg-{}", Uuid::new_v4()));
        let agg = StoreAggregator::new(vec![play, fdroid], Some(root.join("cache"))).unwrap();

        let results = agg.search("vlc", 10).await.unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].package_name, "org.videolan.vlc");
        assert_eq!(results[0].source, StoreSource::FDroid);

        let (source, assets) = agg
            .resolve_download("org.videolan.vlc", None, AndroidAbi::X86_64)
            .await
            .unwrap();
        assert_eq!(source, StoreSource::FDroid);

        let mut progress_events = 0usize;
        let files = agg
            .download_assets_to_staging(&assets, &root.join("stage"), |_| {
                progress_events += 1;
            })
            .await
            .unwrap();

        assert_eq!(files.len(), 1);
        assert!(progress_events >= 1);
        assert_eq!(fs::read(&files[0]).await.unwrap(), payload);

        let _ = fs::remove_dir_all(&root).await;
    }
}
