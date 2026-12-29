//! F-Droid repository client implementing [`AppStoreProvider`].
//!
//! Talks directly to F-Droid's open JSON search and v1 package APIs, requiring zero
//! authentication for open-source Android apps.

use async_trait::async_trait;
use cosmodroid_core::AndroidAbi;
use reqwest::Client;
use serde::Deserialize;

use crate::compat::lookup_compatibility;
use crate::{AppStoreProvider, DownloadAsset, StoreAppDetails, StoreError, StoreSource};

/// Configurable endpoints for [`FDroidProvider`] (defaults to official `f-droid.org`).
#[derive(Debug, Clone)]
pub struct FDroidConfig {
    pub search_base_url: String,
    pub api_base_url: String,
    pub repo_base_url: String,
}

impl Default for FDroidConfig {
    fn default() -> Self {
        Self {
            search_base_url: "https://search.f-droid.org".into(),
            api_base_url: "https://f-droid.org/api/v1".into(),
            repo_base_url: "https://f-droid.org/repo".into(),
        }
    }
}

/// F-Droid store client using the public search and v1 package APIs.
#[derive(Debug, Clone)]
pub struct FDroidProvider {
    client: Client,
    config: FDroidConfig,
}

impl FDroidProvider {
    /// Creates a provider using the default official `f-droid.org` endpoints.
    pub fn new() -> Result<Self, StoreError> {
        Self::with_config(FDroidConfig::default())
    }

    /// Creates a provider pointing at custom endpoints (e.g. a mirror or local test server).
    pub fn with_config(config: FDroidConfig) -> Result<Self, StoreError> {
        let client = Client::builder()
            .user_agent(format!("CosmoDroid/{}", cosmodroid_core::APP_VERSION))
            .build()
            .map_err(|err| StoreError::Transport(err.to_string()))?;
        Ok(Self { client, config })
    }

    async fn fetch_package_api(&self, package_name: &str) -> Result<FDroidPackageApi, StoreError> {
        let url = format!(
            "{}/packages/{package_name}",
            self.config.api_base_url.trim_end_matches('/')
        );
        let resp =
            self.client.get(&url).send().await.map_err(|err| {
                StoreError::Transport(format!("F-Droid API request failed: {err}"))
            })?;
        let status = resp.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(StoreError::NotFound(package_name.to_string()));
        }
        if !status.is_success() {
            return Err(StoreError::Transport(format!(
                "F-Droid API returned HTTP {status} for {package_name}"
            )));
        }
        resp.json::<FDroidPackageApi>()
            .await
            .map_err(|err| StoreError::Protocol(format!("invalid F-Droid package JSON: {err}")))
    }
}

#[async_trait]
impl AppStoreProvider for FDroidProvider {
    fn source(&self) -> StoreSource {
        StoreSource::FDroid
    }

    async fn search(&self, query: &str, limit: usize) -> Result<Vec<StoreAppDetails>, StoreError> {
        if query.trim().is_empty() || limit == 0 {
            return Ok(Vec::new());
        }

        let url = format!(
            "{}/api/search_apps",
            self.config.search_base_url.trim_end_matches('/')
        );
        let resp = self
            .client
            .get(&url)
            .query(&[("q", query)])
            .send()
            .await
            .map_err(|err| StoreError::Transport(format!("F-Droid search failed: {err}")))?;

        let status = resp.status();
        if !status.is_success() {
            return Err(StoreError::Transport(format!(
                "F-Droid search returned HTTP {status}"
            )));
        }

        let body: FDroidSearchResponse = resp
            .json()
            .await
            .map_err(|err| StoreError::Protocol(format!("invalid F-Droid search JSON: {err}")))?;

        let mut results = Vec::new();
        for app in body.apps.into_iter().take(limit) {
            let Some(package_name) = extract_package_from_fdroid_url(&app.url) else {
                continue;
            };
            let compatibility = lookup_compatibility(&package_name);
            results.push(StoreAppDetails {
                package_name,
                title: app.name,
                developer: "F-Droid Community".into(),
                summary: app.summary.clone(),
                description: app.summary,
                version_name: String::new(),
                version_code: 0,
                rating: None,
                icon_url: app.icon,
                screenshot_urls: Vec::new(),
                download_size_bytes: None,
                available_abis: vec![AndroidAbi::X86_64, AndroidAbi::Arm64V8a],
                source: StoreSource::FDroid,
                compatibility,
            });
        }

        Ok(results)
    }

    async fn details(&self, package_name: &str) -> Result<StoreAppDetails, StoreError> {
        let pkg = self.fetch_package_api(package_name).await?;
        let chosen = select_package_entry(&pkg)?;
        let version_name = chosen.version_name.clone();
        let version_code = chosen.version_code;
        let download_size_bytes = chosen.size;
        let compatibility = lookup_compatibility(&pkg.package_name);

        Ok(StoreAppDetails {
            package_name: pkg.package_name.clone(),
            title: pkg.title.unwrap_or_else(|| pkg.package_name.clone()),
            developer: pkg.author.unwrap_or_else(|| "F-Droid Community".into()),
            summary: pkg.summary.clone().unwrap_or_default(),
            description: pkg.description.or(pkg.summary).unwrap_or_default(),
            version_name,
            version_code,
            rating: None,
            icon_url: pkg.icon_url,
            screenshot_urls: Vec::new(),
            download_size_bytes,
            available_abis: vec![AndroidAbi::X86_64, AndroidAbi::Arm64V8a],
            source: StoreSource::FDroid,
            compatibility,
        })
    }

    async fn resolve_download(
        &self,
        package_name: &str,
        _preferred_abi: AndroidAbi,
    ) -> Result<Vec<DownloadAsset>, StoreError> {
        let pkg = self.fetch_package_api(package_name).await?;
        let chosen = select_package_entry(&pkg)?;

        let filename = chosen
            .apk_name
            .clone()
            .unwrap_or_else(|| format!("{}_{}.apk", pkg.package_name, chosen.version_code));
        let url = format!(
            "{}/{}",
            self.config.repo_base_url.trim_end_matches('/'),
            filename.trim_start_matches('/')
        );

        Ok(vec![DownloadAsset {
            filename,
            url,
            size_bytes: chosen.size.unwrap_or(0),
            sha256: chosen.hash.clone(),
            abi: None,
        }])
    }
}

fn select_package_entry(pkg: &FDroidPackageApi) -> Result<&FDroidPackageVersion, StoreError> {
    if let Some(suggested) = pkg.suggested_version_code
        && let Some(entry) = pkg.packages.iter().find(|p| p.version_code == suggested)
    {
        return Ok(entry);
    }
    pkg.packages.first().ok_or_else(|| {
        StoreError::NotFound(format!(
            "F-Droid package '{}' has no downloadable releases",
            pkg.package_name
        ))
    })
}

fn extract_package_from_fdroid_url(url: &str) -> Option<String> {
    url.trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|seg| !seg.is_empty() && seg.contains('.'))
        .map(ToString::to_string)
}

#[derive(Debug, Deserialize)]
struct FDroidSearchResponse {
    #[serde(default)]
    apps: Vec<FDroidSearchApp>,
}

#[derive(Debug, Deserialize)]
struct FDroidSearchApp {
    name: String,
    #[serde(default)]
    summary: String,
    icon: Option<String>,
    url: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FDroidPackageApi {
    package_name: String,
    suggested_version_code: Option<i64>,
    #[serde(default)]
    packages: Vec<FDroidPackageVersion>,
    // Optional extended metadata fields supported by custom mirrors & mock fixtures
    title: Option<String>,
    author: Option<String>,
    summary: Option<String>,
    description: Option<String>,
    icon_url: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FDroidPackageVersion {
    version_name: String,
    version_code: i64,
    apk_name: Option<String>,
    size: Option<u64>,
    hash: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_mock_fdroid_server() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        tokio::spawn(async move {
            for _ in 0..4 {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or_default();

                let (status, body) = if first_line.contains("/api/search_apps") {
                    (
                        "200 OK",
                        r#"{"apps":[{"name":"VLC","summary":"Open source media player","icon":"https://f-droid.org/repo/org.videolan.vlc/icon.png","url":"https://f-droid.org/en/packages/org.videolan.vlc/"}]}"#,
                    )
                } else if first_line.contains("/api/v1/packages/org.videolan.vlc") {
                    (
                        "200 OK",
                        r#"{"packageName":"org.videolan.vlc","suggestedVersionCode":13050708,"packages":[{"versionName":"3.5.7","versionCode":13050708,"size":45000000,"hash":"deadbeef"}]}"#,
                    )
                } else {
                    ("404 Not Found", r#"{"error":"not found"}"#)
                };

                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
            }
        });

        format!("http://{addr}")
    }

    #[tokio::test]
    async fn searches_fetches_details_and_resolves_apk_from_mock_fdroid() {
        let base = spawn_mock_fdroid_server().await;
        let provider = FDroidProvider::with_config(FDroidConfig {
            search_base_url: base.clone(),
            api_base_url: format!("{base}/api/v1"),
            repo_base_url: format!("{base}/repo"),
        })
        .unwrap();

        let items = provider.search("vlc", 10).await.unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].package_name, "org.videolan.vlc");
        assert_eq!(items[0].compatibility, crate::CompatibilityBadge::Verified);

        let details = provider.details("org.videolan.vlc").await.unwrap();
        assert_eq!(details.version_name, "3.5.7");
        assert_eq!(details.version_code, 13_050_708);

        let assets = provider
            .resolve_download("org.videolan.vlc", AndroidAbi::X86_64)
            .await
            .unwrap();
        assert_eq!(assets.len(), 1);
        assert_eq!(assets[0].filename, "org.videolan.vlc_13050708.apk");
        assert_eq!(
            assets[0].url,
            format!("{base}/repo/org.videolan.vlc_13050708.apk")
        );
        assert_eq!(assets[0].sha256.as_deref(), Some("deadbeef"));
    }
}
