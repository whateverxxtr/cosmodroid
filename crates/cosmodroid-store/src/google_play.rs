//! Google Play Store metadata & `FDFE` `Protobuf` delivery client implementing [`AppStoreProvider`].
//!
//! Architecture:
//! - **Metadata & Search (no login required):** Queries the public Google Play web storefront
//!   and parses embedded `JSON-LD` (`SoftwareApplication`) and store listings for titles,
//!   developers, ratings, icons, and descriptions.
//! - **Split-APK & `OBB` Download Resolution:** Uses [`PlayAuthSession`] (either obtained from
//!   an Aurora-compatible anonymous token dispenser or supplied via a personal Google OAuth/AAS
//!   session) with [`DeviceProfile`] spoofing headers to invoke `FDFE` `/purchase` and `/delivery`,
//!   decoding the binary `Protobuf` [`ParsedDeliveryData`] into [`DownloadAsset`] entries filtered
//!   for the target [`AndroidAbi`].

use std::collections::BTreeSet;
use std::sync::Arc;

use async_trait::async_trait;
use cosmodroid_core::{AndroidAbi, DeviceProfile};
use reqwest::Client;
use reqwest::header::{ACCEPT_LANGUAGE, AUTHORIZATION, HeaderMap, HeaderValue, USER_AGENT};
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;

use crate::compat::lookup_compatibility;
use crate::protobuf_wire::{ParsedDeliveryData, abi_from_split_name, decode_delivery_response};
use crate::{AppStoreProvider, DownloadAsset, StoreAppDetails, StoreError, StoreSource};

/// Authenticated Google Play `FDFE` session (anonymous dispenser or personal account).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayAuthSession {
    pub email: String,
    pub auth_token: String,
    pub gsf_id: String,
    pub device_checkin_consistency_token: Option<String>,
    pub is_anonymous: bool,
}

/// Endpoint and device spoofing configuration for [`GooglePlayProvider`].
#[derive(Debug, Clone)]
pub struct GooglePlayConfig {
    pub web_base_url: String,
    pub fdfe_base_url: String,
    /// Optional Aurora-compatible anonymous token dispenser endpoint (`POST` JSON).
    pub dispenser_url: Option<String>,
    pub locale: String,
    pub country: String,
    pub device_profile: DeviceProfile,
}

impl Default for GooglePlayConfig {
    fn default() -> Self {
        Self {
            web_base_url: "https://play.google.com".into(),
            fdfe_base_url: "https://android.clients.google.com/fdfe".into(),
            dispenser_url: None,
            locale: "en_US".into(),
            country: "US".into(),
            device_profile: DeviceProfile::rog_phone_9(),
        }
    }
}

/// Google Play Store client supporting public catalog browsing and `FDFE` `Protobuf` downloads.
#[derive(Debug, Clone)]
pub struct GooglePlayProvider {
    client: Client,
    config: GooglePlayConfig,
    session: Arc<RwLock<Option<PlayAuthSession>>>,
}

impl GooglePlayProvider {
    /// Creates a provider with default `play.google.com` & `FDFE` endpoints.
    pub fn new() -> Result<Self, StoreError> {
        Self::with_config(GooglePlayConfig::default(), None)
    }

    /// Creates a provider with custom configuration and an optional pre-authenticated session.
    pub fn with_config(
        config: GooglePlayConfig,
        session: Option<PlayAuthSession>,
    ) -> Result<Self, StoreError> {
        let client = Client::builder()
            .build()
            .map_err(|err| StoreError::Transport(err.to_string()))?;
        Ok(Self {
            client,
            config,
            session: Arc::new(RwLock::new(session)),
        })
    }

    /// Installs or replaces the active [`PlayAuthSession`] (e.g. after personal login).
    pub async fn set_session(&self, session: PlayAuthSession) {
        *self.session.write().await = Some(session);
    }

    /// Clears the active [`PlayAuthSession`].
    pub async fn clear_session(&self) {
        *self.session.write().await = None;
    }

    /// Returns a clone of the currently active [`PlayAuthSession`], if any.
    pub async fn current_session(&self) -> Option<PlayAuthSession> {
        self.session.read().await.clone()
    }

    /// Returns the configured default token dispenser URL, if any.
    pub fn dispenser_url(&self) -> Option<&str> {
        self.config.dispenser_url.as_deref()
    }

    /// Requests an anonymous session from the configured Aurora-compatible token dispenser.
    pub async fn authenticate_anonymous(&self) -> Result<PlayAuthSession, StoreError> {
        let dispenser_url = self
            .config
            .dispenser_url
            .as_deref()
            .ok_or(StoreError::AuthRequired(StoreSource::GooglePlay))?;
        self.authenticate_anonymous_at(dispenser_url).await
    }

    /// Requests an anonymous session from an explicit Aurora-compatible token dispenser URL.
    pub async fn authenticate_anonymous_at(
        &self,
        dispenser_url: &str,
    ) -> Result<PlayAuthSession, StoreError> {
        let body = serde_json::json!({
            "UserReadableName": self.config.device_profile.display_name,
            "Build.MANUFACTURER": self.config.device_profile.manufacturer,
            "Build.MODEL": self.config.device_profile.model,
            "Build.BRAND": self.config.device_profile.brand,
            "Build.DEVICE": self.config.device_profile.device_codename,
            "Build.VERSION.SDK_INT": self.config.device_profile.sdk_version.to_string(),
            "Platforms": self
                .config
                .device_profile
                .supported_abis
                .iter()
                .map(|a| a.as_android_str())
                .collect::<Vec<_>>()
                .join(","),
        });

        let resp = self
            .client
            .post(dispenser_url)
            .header(
                USER_AGENT,
                format!("CosmoDroid/{}", cosmodroid_core::APP_VERSION),
            )
            .json(&body)
            .send()
            .await
            .map_err(|err| {
                StoreError::Transport(format!("token dispenser request failed: {err}"))
            })?;

        let status = resp.status();
        if !status.is_success() {
            return Err(StoreError::Transport(format!(
                "token dispenser returned HTTP {status}"
            )));
        }

        let payload: DispenserResponse = resp.json().await.map_err(|err| {
            StoreError::Protocol(format!("invalid token dispenser response JSON: {err}"))
        })?;

        let session = PlayAuthSession {
            email: payload.email,
            auth_token: payload.auth,
            gsf_id: payload.gsf_id,
            device_checkin_consistency_token: payload.device_check_in_consistency_token,
            is_anonymous: true,
        };
        self.set_session(session.clone()).await;
        Ok(session)
    }

    /// Builds a spoofed `Android-Finsky` User-Agent string from the configured [`DeviceProfile`].
    pub fn finsky_user_agent(&self) -> String {
        let p = &self.config.device_profile;
        let abis = p
            .supported_abis
            .iter()
            .map(|a| a.as_android_str())
            .collect::<Vec<_>>()
            .join(";");
        format!(
            "Android-Finsky/43.2.18-31 (api=3,versionCode=84321830,sdk={},device={},hardware={},product={},platformVersionRelease=15,model={},buildId=AP4A.250105.002,isWideScreen=0,supportedAbis={abis})",
            p.sdk_version, p.device_codename, p.device_codename, p.device_codename, p.model
        )
    }

    async fn ensure_session(&self) -> Result<PlayAuthSession, StoreError> {
        if let Some(existing) = self.current_session().await {
            return Ok(existing);
        }
        if self.config.dispenser_url.is_some() {
            return self.authenticate_anonymous().await;
        }
        Err(StoreError::AuthRequired(StoreSource::GooglePlay))
    }

    fn build_fdfe_headers(&self, session: &PlayAuthSession) -> Result<HeaderMap, StoreError> {
        let mut headers = HeaderMap::new();
        let auth = HeaderValue::from_str(&format!("Bearer {}", session.auth_token))
            .map_err(|err| StoreError::Protocol(format!("invalid auth header: {err}")))?;
        let ua = HeaderValue::from_str(&self.finsky_user_agent())
            .map_err(|err| StoreError::Protocol(format!("invalid user-agent: {err}")))?;
        let lang = HeaderValue::from_str(&self.config.locale.replace('_', "-"))
            .map_err(|err| StoreError::Protocol(format!("invalid locale header: {err}")))?;
        let gsf = HeaderValue::from_str(&session.gsf_id)
            .map_err(|err| StoreError::Protocol(format!("invalid gsf_id header: {err}")))?;

        headers.insert(AUTHORIZATION, auth);
        headers.insert(USER_AGENT, ua);
        headers.insert(ACCEPT_LANGUAGE, lang);
        headers.insert("X-DFE-Device-Id", gsf);
        if let Some(token) = &session.device_checkin_consistency_token
            && let Ok(val) = HeaderValue::from_str(token)
        {
            headers.insert("X-DFE-Device-Checkin-Consistency-Token", val);
        }
        Ok(headers)
    }

    async fn fetch_fdfe_delivery(
        &self,
        package_name: &str,
        version_code: i64,
        session: &PlayAuthSession,
    ) -> Result<ParsedDeliveryData, StoreError> {
        let headers = self.build_fdfe_headers(session)?;
        let base = self.config.fdfe_base_url.trim_end_matches('/');
        let vc_str = version_code.max(1).to_string();

        // Step 1: Acquire free license via `/purchase` (required by Play FDFE before `/delivery`)
        let purchase_resp = self
            .client
            .post(format!("{base}/purchase"))
            .headers(headers.clone())
            .query(&[("doc", package_name), ("ot", "1"), ("vc", vc_str.as_str())])
            .send()
            .await
            .map_err(|err| StoreError::Transport(format!("FDFE purchase failed: {err}")))?;

        if purchase_resp.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Err(StoreError::AuthRequired(StoreSource::GooglePlay));
        }

        // Step 2: Request Protobuf delivery URLs via `/delivery`
        let delivery_resp = self
            .client
            .get(format!("{base}/delivery"))
            .headers(headers)
            .query(&[("doc", package_name), ("ot", "1"), ("vc", vc_str.as_str())])
            .send()
            .await
            .map_err(|err| StoreError::Transport(format!("FDFE delivery failed: {err}")))?;

        let status = delivery_resp.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(StoreError::AuthRequired(StoreSource::GooglePlay));
        }
        if !status.is_success() {
            return Err(StoreError::Transport(format!(
                "FDFE delivery returned HTTP {status} for {package_name}"
            )));
        }

        let raw_bytes = delivery_resp
            .bytes()
            .await
            .map_err(|err| StoreError::Transport(format!("failed reading FDFE body: {err}")))?;

        decode_delivery_response(&raw_bytes)
    }
}

#[async_trait]
impl AppStoreProvider for GooglePlayProvider {
    fn source(&self) -> StoreSource {
        StoreSource::GooglePlay
    }

    async fn search(&self, query: &str, limit: usize) -> Result<Vec<StoreAppDetails>, StoreError> {
        if query.trim().is_empty() || limit == 0 {
            return Ok(Vec::new());
        }

        let url = format!(
            "{}/store/search",
            self.config.web_base_url.trim_end_matches('/')
        );
        let resp = self
            .client
            .get(&url)
            .header(
                USER_AGENT,
                "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
            )
            .query(&[
                ("q", query),
                ("c", "apps"),
                ("hl", self.config.locale.as_str()),
                ("gl", self.config.country.as_str()),
            ])
            .send()
            .await
            .map_err(|err| StoreError::Transport(format!("Google Play search failed: {err}")))?;

        let status = resp.status();
        if !status.is_success() {
            return Err(StoreError::Transport(format!(
                "Google Play storefront search returned HTTP {status}"
            )));
        }

        let html = resp
            .text()
            .await
            .map_err(|err| StoreError::Transport(err.to_string()))?;

        let mut items = parse_play_search_html(&html, limit);
        if items.is_empty()
            && looks_like_package_id(query.trim())
            && let Ok(detail) = self.details(query.trim()).await
        {
            items.push(detail);
        }
        Ok(items)
    }

    async fn details(&self, package_name: &str) -> Result<StoreAppDetails, StoreError> {
        let url = format!(
            "{}/store/apps/details",
            self.config.web_base_url.trim_end_matches('/')
        );
        let resp = self
            .client
            .get(&url)
            .header(
                USER_AGENT,
                "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
            )
            .query(&[
                ("id", package_name),
                ("hl", self.config.locale.as_str()),
                ("gl", self.config.country.as_str()),
            ])
            .send()
            .await
            .map_err(|err| StoreError::Transport(format!("Google Play details failed: {err}")))?;

        let status = resp.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(StoreError::NotFound(package_name.to_string()));
        }
        if !status.is_success() {
            return Err(StoreError::Transport(format!(
                "Google Play details returned HTTP {status}"
            )));
        }

        let html = resp
            .text()
            .await
            .map_err(|err| StoreError::Transport(err.to_string()))?;

        parse_play_details_html(package_name, &html)
    }

    async fn resolve_download(
        &self,
        package_name: &str,
        preferred_abi: AndroidAbi,
    ) -> Result<Vec<DownloadAsset>, StoreError> {
        let session = self.ensure_session().await?;
        let version_code = self
            .details(package_name)
            .await
            .map_or(1, |d| d.version_code.max(1));

        let delivery = self
            .fetch_fdfe_delivery(package_name, version_code, &session)
            .await?;

        Ok(delivery_to_download_assets(
            package_name,
            &delivery,
            preferred_abi,
        ))
    }
}

/// Converts a decoded `FDFE` [`ParsedDeliveryData`] into filtered [`DownloadAsset`] entries,
/// keeping the base APK, the matching ABI split (or fallback if absent), all non-ABI config
/// splits (DPI/locale/feature), and any `OBB` expansion files.
pub fn delivery_to_download_assets(
    package_name: &str,
    delivery: &ParsedDeliveryData,
    preferred_abi: AndroidAbi,
) -> Vec<DownloadAsset> {
    let mut assets = Vec::new();
    if !delivery.download_url.is_empty() {
        assets.push(DownloadAsset {
            filename: format!("{package_name}.base.apk"),
            url: delivery.download_url.clone(),
            size_bytes: delivery.download_size,
            sha256: delivery.sha256.clone(),
            abi: None,
        });
    }

    let abi_splits: Vec<_> = delivery
        .splits
        .iter()
        .filter_map(|s| abi_from_split_name(&s.name).map(|abi| (abi, s)))
        .collect();

    if let Some((abi, chosen)) = abi_splits
        .iter()
        .find(|(abi, _)| *abi == preferred_abi)
        .or_else(|| abi_splits.first())
    {
        assets.push(DownloadAsset {
            filename: format!(
                "{package_name}.{}.apk",
                sanitize_split_filename(&chosen.name)
            ),
            url: chosen.download_url.clone(),
            size_bytes: chosen.download_size,
            sha256: chosen.sha256.clone(),
            abi: Some(*abi),
        });
    }

    for split in &delivery.splits {
        if abi_from_split_name(&split.name).is_none() && !split.download_url.is_empty() {
            assets.push(DownloadAsset {
                filename: format!(
                    "{package_name}.{}.apk",
                    sanitize_split_filename(&split.name)
                ),
                url: split.download_url.clone(),
                size_bytes: split.download_size,
                sha256: split.sha256.clone(),
                abi: None,
            });
        }
    }

    for obb in &delivery.expansion_files {
        let prefix = if obb.file_type == 1 { "patch" } else { "main" };
        assets.push(DownloadAsset {
            filename: format!("{prefix}.{}.{package_name}.obb", obb.version_code),
            url: obb.download_url.clone(),
            size_bytes: obb.size,
            sha256: None,
            abi: None,
        });
    }

    assets
}

/// Parses app details from a Google Play web storefront HTML page (`JSON-LD` + fallback meta tags).
pub fn parse_play_details_html(
    package_name: &str,
    html: &str,
) -> Result<StoreAppDetails, StoreError> {
    if let Some(ld) = extract_software_application_jsonld(html) {
        let summary = first_sentence(ld.description.as_deref());
        return Ok(StoreAppDetails {
            package_name: package_name.to_string(),
            title: ld.name.unwrap_or_else(|| package_name.to_string()),
            developer: ld
                .author
                .and_then(|a| a.name)
                .unwrap_or_else(|| "Google Play Developer".into()),
            summary,
            description: ld.description.unwrap_or_default(),
            version_name: ld.software_version.unwrap_or_default(),
            version_code: 1,
            rating: ld.aggregate_rating.and_then(|r| r.rating_value),
            icon_url: ld.image,
            screenshot_urls: ld.screenshot.into_vec(),
            download_size_bytes: None,
            available_abis: vec![AndroidAbi::X86_64, AndroidAbi::Arm64V8a],
            source: StoreSource::GooglePlay,
            compatibility: lookup_compatibility(package_name),
        });
    }

    let title = extract_meta_content(html, "og:title")
        .map(|t| t.trim_end_matches(" - Apps on Google Play").to_string())
        .ok_or_else(|| {
            StoreError::Protocol(format!(
                "could not extract Google Play metadata for {package_name}"
            ))
        })?;
    let description = extract_meta_content(html, "og:description").unwrap_or_default();
    let icon_url = extract_meta_content(html, "og:image");

    Ok(StoreAppDetails {
        package_name: package_name.to_string(),
        title,
        developer: "Google Play Developer".into(),
        summary: first_sentence(Some(&description)),
        description,
        version_name: String::new(),
        version_code: 1,
        rating: None,
        icon_url,
        screenshot_urls: Vec::new(),
        download_size_bytes: None,
        available_abis: vec![AndroidAbi::X86_64, AndroidAbi::Arm64V8a],
        source: StoreSource::GooglePlay,
        compatibility: lookup_compatibility(package_name),
    })
}

/// Parses search result cards from a Google Play web search HTML page.
pub fn parse_play_search_html(html: &str, limit: usize) -> Vec<StoreAppDetails> {
    let mut results = Vec::new();
    let mut seen = BTreeSet::new();

    // Strategy 1: Structured JSON-LD `ItemList` or `SoftwareApplication` blocks
    for block in extract_jsonld_blocks(html) {
        if let Ok(list) = serde_json::from_str::<JsonLdItemList>(&block) {
            for elem in list.item_list_element {
                if let Some(pkg) = elem.url.as_deref().and_then(extract_id_query_param)
                    && seen.insert(pkg.clone())
                {
                    results.push(StoreAppDetails {
                        compatibility: lookup_compatibility(&pkg),
                        package_name: pkg.clone(),
                        title: elem.name.unwrap_or(pkg),
                        developer: elem.developer.unwrap_or_else(|| "Google Play".into()),
                        summary: elem.summary.clone().unwrap_or_default(),
                        description: elem.summary.unwrap_or_default(),
                        version_name: String::new(),
                        version_code: 1,
                        rating: elem.rating,
                        icon_url: elem.image,
                        screenshot_urls: Vec::new(),
                        download_size_bytes: None,
                        available_abis: vec![AndroidAbi::X86_64, AndroidAbi::Arm64V8a],
                        source: StoreSource::GooglePlay,
                    });
                    if results.len() >= limit {
                        return results;
                    }
                }
            }
        }
    }

    // Strategy 2: Extract `/store/apps/details?id=<pkg>` links from Play storefront HTML
    let marker = "/store/apps/details?id=";
    let mut rest = html;
    while let Some(idx) = rest.find(marker) {
        rest = &rest[idx + marker.len()..];
        let pkg: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '_')
            .collect();
        if looks_like_package_id(&pkg) && seen.insert(pkg.clone()) {
            let title = extract_nearby_title(rest).unwrap_or_else(|| prettify_package_title(&pkg));
            results.push(StoreAppDetails {
                compatibility: lookup_compatibility(&pkg),
                package_name: pkg,
                title,
                developer: "Google Play".into(),
                summary: String::new(),
                description: String::new(),
                version_name: String::new(),
                version_code: 1,
                rating: None,
                icon_url: None,
                screenshot_urls: Vec::new(),
                download_size_bytes: None,
                available_abis: vec![AndroidAbi::X86_64, AndroidAbi::Arm64V8a],
                source: StoreSource::GooglePlay,
            });
            if results.len() >= limit {
                break;
            }
        }
    }

    results
}

fn extract_jsonld_blocks(html: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let needle = "application/ld+json";
    let mut cursor = html;

    while let Some(pos) = cursor.find(needle) {
        let after_type = &cursor[pos + needle.len()..];
        let Some(gt) = after_type.find('>') else {
            break;
        };
        let body_start = &after_type[gt + 1..];
        let Some(end) = body_start.find("</script>") else {
            break;
        };
        blocks.push(body_start[..end].trim().to_string());
        cursor = &body_start[end + "</script>".len()..];
    }
    blocks
}

fn extract_software_application_jsonld(html: &str) -> Option<JsonLdSoftwareApp> {
    for block in extract_jsonld_blocks(html) {
        if let Ok(app) = serde_json::from_str::<JsonLdSoftwareApp>(&block)
            && app.name.is_some()
        {
            return Some(app);
        }
    }
    None
}

fn extract_meta_content(html: &str, property: &str) -> Option<String> {
    let needle = format!("property=\"{property}\"");
    let pos = html.find(&needle)?;
    let window = &html[pos..html.len().min(pos + 512)];
    let content_key = "content=\"";
    let cpos = window.find(content_key)?;
    let rest = &window[cpos + content_key.len()..];
    let end = rest.find('"')?;
    Some(html_unescape(&rest[..end]))
}

fn extract_nearby_title(after_pkg: &str) -> Option<String> {
    let window = &after_pkg[..after_pkg.len().min(256)];
    let key = "title=\"";
    let pos = window.find(key)?;
    let rest = &window[pos + key.len()..];
    let end = rest.find('"')?;
    let title = html_unescape(&rest[..end]);
    if title.is_empty() { None } else { Some(title) }
}

fn extract_id_query_param(url: &str) -> Option<String> {
    let idx = url.find("id=")?;
    let pkg: String = url[idx + 3..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '_')
        .collect();
    if looks_like_package_id(&pkg) {
        Some(pkg)
    } else {
        None
    }
}

fn looks_like_package_id(candidate: &str) -> bool {
    candidate.contains('.')
        && !candidate.starts_with('.')
        && !candidate.ends_with('.')
        && candidate
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
}

fn prettify_package_title(pkg: &str) -> String {
    pkg.rsplit('.').next().unwrap_or(pkg).replace('_', " ")
}

fn first_sentence(text: Option<&str>) -> String {
    let Some(t) = text else {
        return String::new();
    };
    let trimmed = t.trim();
    trimmed
        .split('\n')
        .next()
        .unwrap_or(trimmed)
        .chars()
        .take(140)
        .collect()
}

fn sanitize_split_filename(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn html_unescape(raw: &str) -> String {
    raw.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DispenserResponse {
    email: String,
    auth: String,
    gsf_id: String,
    device_check_in_consistency_token: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct JsonLdSoftwareApp {
    name: Option<String>,
    description: Option<String>,
    image: Option<String>,
    software_version: Option<String>,
    author: Option<JsonLdAuthor>,
    aggregate_rating: Option<JsonLdRating>,
    #[serde(default)]
    screenshot: StringOrVec,
}

#[derive(Debug, Deserialize)]
struct JsonLdAuthor {
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct JsonLdRating {
    #[serde(deserialize_with = "deserialize_opt_f32_from_str_or_num")]
    rating_value: Option<f32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(untagged)]
enum StringOrVec {
    #[default]
    Empty,
    One(String),
    Many(Vec<String>),
}

impl StringOrVec {
    fn into_vec(self) -> Vec<String> {
        match self {
            Self::Empty => Vec::new(),
            Self::One(s) => vec![s],
            Self::Many(v) => v,
        }
    }
}

fn deserialize_opt_f32_from_str_or_num<'de, D>(deserializer: D) -> Result<Option<f32>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        Num(f32),
        Str(String),
    }
    Ok(
        Option::<Raw>::deserialize(deserializer)?.and_then(|v| match v {
            Raw::Num(n) => Some(n),
            Raw::Str(s) => s.parse::<f32>().ok(),
        }),
    )
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct JsonLdItemList {
    #[serde(default)]
    item_list_element: Vec<JsonLdListItem>,
}

#[derive(Debug, Deserialize)]
struct JsonLdListItem {
    name: Option<String>,
    url: Option<String>,
    image: Option<String>,
    developer: Option<String>,
    summary: Option<String>,
    rating: Option<f32>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protobuf_wire::{
        ExpansionFileEntry, SplitDeliveryEntry, encode_delivery_response_wrapper,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_mock_google_play_server() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        tokio::spawn(async move {
            for _ in 0..8 {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 8192];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or_default();

                if first_line.starts_with("POST /dispenser") {
                    let body = r#"{"email":"anon@example.invalid","auth":"token-xyz","gsfId":"391234567890","deviceCheckInConsistencyToken":"chk-1"}"#;
                    write_http(&mut socket, "200 OK", "application/json", body.as_bytes()).await;
                } else if first_line.contains("/store/search") {
                    let html = r#"<html><body><a href="/store/apps/details?id=com.supercell.brawlstars" title="Brawl Stars">Brawl Stars</a></body></html>"#;
                    write_http(&mut socket, "200 OK", "text/html", html.as_bytes()).await;
                } else if first_line.contains("/store/apps/details") {
                    let html = r#"<html><head><script type="application/ld+json">{"@type":"SoftwareApplication","name":"Brawl Stars","description":"Fast-paced 3v3 multiplayer!","image":"https://cdn.example.invalid/icon.png","author":{"name":"Supercell"},"aggregateRating":{"ratingValue":"4.6"}}</script></head></html>"#;
                    write_http(&mut socket, "200 OK", "text/html", html.as_bytes()).await;
                } else if first_line.contains("/fdfe/purchase") {
                    write_http(&mut socket, "200 OK", "application/x-protobuf", &[]).await;
                } else if first_line.contains("/fdfe/delivery") {
                    let wire = encode_delivery_response_wrapper(&ParsedDeliveryData {
                        download_size: 50_000_000,
                        download_url: "https://cdn.example.invalid/base.apk".into(),
                        sha256: Some("basehash".into()),
                        splits: vec![
                            SplitDeliveryEntry {
                                name: "config.x86_64".into(),
                                download_url: "https://cdn.example.invalid/x86_64.apk".into(),
                                download_size: 20_000_000,
                                sha256: Some("x86hash".into()),
                            },
                            SplitDeliveryEntry {
                                name: "config.arm64_v8a".into(),
                                download_url: "https://cdn.example.invalid/arm64.apk".into(),
                                download_size: 19_000_000,
                                sha256: Some("armhash".into()),
                            },
                            SplitDeliveryEntry {
                                name: "config.xxhdpi".into(),
                                download_url: "https://cdn.example.invalid/dpi.apk".into(),
                                download_size: 5_000_000,
                                sha256: None,
                            },
                        ],
                        expansion_files: vec![ExpansionFileEntry {
                            file_type: 0,
                            version_code: 99,
                            size: 120_000_000,
                            download_url: "https://cdn.example.invalid/main.99.obb".into(),
                        }],
                    });
                    write_http(&mut socket, "200 OK", "application/x-protobuf", &wire).await;
                } else {
                    write_http(&mut socket, "404 Not Found", "text/plain", b"not found").await;
                }
            }
        });

        format!("http://{addr}")
    }

    async fn write_http(
        socket: &mut tokio::net::TcpStream,
        status: &str,
        content_type: &str,
        body: &[u8],
    ) {
        let header = format!(
            "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = socket.write_all(header.as_bytes()).await;
        let _ = socket.write_all(body).await;
    }

    #[tokio::test]
    async fn authenticates_searches_and_decodes_fdfe_split_apks() {
        let base = spawn_mock_google_play_server().await;
        let provider = GooglePlayProvider::with_config(
            GooglePlayConfig {
                web_base_url: base.clone(),
                fdfe_base_url: format!("{base}/fdfe"),
                dispenser_url: Some(format!("{base}/dispenser")),
                ..GooglePlayConfig::default()
            },
            None,
        )
        .unwrap();

        let search_results = provider.search("brawl", 5).await.unwrap();
        assert_eq!(search_results.len(), 1);
        assert_eq!(search_results[0].package_name, "com.supercell.brawlstars");
        assert_eq!(search_results[0].title, "Brawl Stars");

        let details = provider.details("com.supercell.brawlstars").await.unwrap();
        assert_eq!(details.developer, "Supercell");
        assert_eq!(details.rating, Some(4.6));
        assert_eq!(
            details.compatibility,
            crate::CompatibilityBadge::RequiresArmTranslator
        );

        let assets = provider
            .resolve_download("com.supercell.brawlstars", AndroidAbi::X86_64)
            .await
            .unwrap();
        // Base APK + x86_64 split (not arm64) + xxhdpi split + OBB
        assert_eq!(assets.len(), 4);
        assert!(assets.iter().any(|a| a.abi == Some(AndroidAbi::X86_64)));
        assert!(!assets.iter().any(|a| a.abi == Some(AndroidAbi::Arm64V8a)));
        assert!(assets.iter().any(|a| {
            std::path::Path::new(&a.filename)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("obb"))
        }));
    }
}
