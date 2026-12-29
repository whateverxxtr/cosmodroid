//! GitHub Releases self-updater with SHA-256 checksums, optional Ed25519 signature verification,
//! zip-slip protection, Flatpak detection, and atomic binary replacement (`rename` over running ELF).

use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use futures_util::StreamExt;
use reqwest::Client;
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::process::Command;
use zip::ZipArchive;

use crate::UpdaterError;

/// Production GitHub REST API base URL.
pub const DEFAULT_GITHUB_API_BASE: &str = "https://api.github.com";

/// Known `CosmoDroid` executable names eligible for atomic self-update replacement.
const KNOWN_BINARIES: &[&str] = &[
    "cosmodroid",
    "cosmodroid-daemon",
    "cosmodroid-ui",
    "cosmodroid-guest-agent",
];

/// Configuration pointing the self-updater at a specific GitHub repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateSource {
    /// Repository slug in `owner/repo` format (e.g. `"cosmodroid/cosmodroid"`).
    pub github_repo: String,
    /// GitHub REST API origin (overrideable for local mock testing or enterprise mirrors).
    pub api_base_url: String,
    /// When `true`, also consider pre-release tags (`-rc.1`, `-beta.1`).
    pub include_prereleases: bool,
}

impl UpdateSource {
    /// Builds a standard GitHub.com update source for `owner/repo`.
    pub fn github(repo: impl Into<String>) -> Self {
        Self {
            github_repo: repo.into(),
            api_base_url: DEFAULT_GITHUB_API_BASE.into(),
            include_prereleases: false,
        }
    }
}

/// Normalized metadata describing a single downloadable GitHub Release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitHubReleaseInfo {
    pub tag_name: String,
    pub version: String,
    pub name: String,
    pub body: String,
    pub html_url: String,
    pub published_at: String,
    pub prerelease: bool,
    pub asset_name: String,
    pub asset_download_url: String,
    pub asset_size_bytes: u64,
    pub checksums_url: Option<String>,
    pub signature_url: Option<String>,
}

/// Outcome of comparing the running `CosmoDroid` version against GitHub Releases.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub repo: String,
    pub release: Option<GitHubReleaseInfo>,
    pub managed_by_flatpak: bool,
}

/// Result returned after downloading, verifying, and atomically installing a release archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateApplyOutcome {
    pub installed_version: String,
    pub install_dir: PathBuf,
    pub updated_binaries: Vec<String>,
    pub asset_sha256: String,
    pub restart_required: bool,
}

#[derive(Debug, Deserialize)]
struct RawGitHubRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<RawGitHubAsset>,
}

#[derive(Debug, Deserialize)]
struct RawGitHubAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

/// Returns `true` when running inside a read-only Flatpak sandbox.
pub fn is_flatpak_sandbox() -> bool {
    std::env::var_os("FLATPAK_ID").is_some() || Path::new("/.flatpak-info").exists()
}

/// Resolves the target binary directory for self-updates (the directory containing the
/// current executable if writable, otherwise `~/.local/bin`).
pub fn detect_install_bin_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let probe = dir.join(".cosmodroid-write-probe");
        if fs::write(&probe, b"").is_ok() {
            let _ = fs::remove_file(&probe);
            return dir.to_path_buf();
        }
    }
    std::env::var_os("HOME").map_or_else(
        || PathBuf::from("/tmp/cosmodroid-bin"),
        |h| PathBuf::from(h).join(".local/bin"),
    )
}

/// Validates and splits a GitHub `owner/repo` slug, rejecting traversal or URL injection.
pub fn parse_github_repo_slug(slug: &str) -> Result<(&str, &str), UpdaterError> {
    let trimmed = slug
        .trim()
        .trim_start_matches("https://github.com/")
        .trim_start_matches("http://github.com/")
        .trim_end_matches(".git")
        .trim_matches('/');
    let Some((owner, repo)) = trimmed.split_once('/') else {
        return Err(UpdaterError::InvalidRepoSlug(slug.to_string()));
    };
    let valid_part = |s: &str| {
        !s.is_empty()
            && !s.contains('/')
            && !s.starts_with('.')
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    if !valid_part(owner) || !valid_part(repo) {
        return Err(UpdaterError::InvalidRepoSlug(slug.to_string()));
    }
    Ok((owner, repo))
}

/// Parses a GitHub release tag (e.g. `"v1.0.1"` or `"1.0.1-rc.1"`) into a [`Version`].
pub fn parse_release_version(tag: &str) -> Result<Version, UpdaterError> {
    let cleaned = tag.trim().trim_start_matches(['v', 'V']);
    Version::parse(cleaned)
        .map_err(|e| UpdaterError::InvalidVersion(tag.to_string(), e.to_string()))
}

/// Parses a standard `sha256sum` file (`<64-hex>  <filename>`) to extract the digest for `asset_name`.
pub fn parse_sha256sums(content: &str, asset_name: &str) -> Option<String> {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        let base = Path::new(name)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(name);
        if base == asset_name && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Builds a configured HTTP client with the required GitHub `User-Agent` header.
///
/// If `COSMODROID_GITHUB_TOKEN` is set in the environment, attaches it as a Bearer
/// token to raise GitHub REST API rate limits.
pub fn build_github_client() -> Result<Client, UpdaterError> {
    let mut headers = reqwest::header::HeaderMap::new();
    if let Ok(token) = std::env::var("COSMODROID_GITHUB_TOKEN") {
        let trimmed = token.trim();
        if !trimmed.is_empty()
            && let Ok(val) = reqwest::header::HeaderValue::from_str(&format!("Bearer {trimmed}"))
        {
            headers.insert(reqwest::header::AUTHORIZATION, val);
        }
    }
    Ok(Client::builder()
        .user_agent(format!("CosmoDroid/{}", cosmodroid_core::APP_VERSION))
        .default_headers(headers)
        .build()?)
}

/// Queries GitHub Releases for `source` and checks whether a newer version than `current_version`
/// is published for the current CPU architecture (`x86_64` / `aarch64`).
pub async fn check_for_updates(
    client: &Client,
    source: &UpdateSource,
    current_version: &str,
) -> Result<UpdateCheckResult, UpdaterError> {
    let (owner, repo) = parse_github_repo_slug(&source.github_repo)?;
    let current = parse_release_version(current_version)?;
    let base = source.api_base_url.trim_end_matches('/');

    let raw_release = if source.include_prereleases {
        let url = format!("{base}/repos/{owner}/{repo}/releases?per_page=10");
        let list: Vec<RawGitHubRelease> = client
            .get(&url)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        list.into_iter().find(|r| !r.draft)
    } else {
        let url = format!("{base}/repos/{owner}/{repo}/releases/latest");
        let resp = client
            .get(&url)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            None
        } else {
            let rel: RawGitHubRelease = resp.error_for_status()?.json().await?;
            (!rel.draft).then_some(rel)
        }
    };

    let managed_by_flatpak = is_flatpak_sandbox();
    let Some(raw) = raw_release else {
        return Ok(UpdateCheckResult {
            current_version: current.to_string(),
            latest_version: current.to_string(),
            update_available: false,
            repo: format!("{owner}/{repo}"),
            release: None,
            managed_by_flatpak,
        });
    };

    let latest = parse_release_version(&raw.tag_name)?;
    let update_available = latest > current;
    let release = select_linux_release_info(raw, &latest, std::env::consts::ARCH)?;

    Ok(UpdateCheckResult {
        current_version: current.to_string(),
        latest_version: latest.to_string(),
        update_available,
        repo: format!("{owner}/{repo}"),
        release: Some(release),
        managed_by_flatpak,
    })
}

fn select_linux_release_info(
    raw: RawGitHubRelease,
    version: &Version,
    arch: &str,
) -> Result<GitHubReleaseInfo, UpdaterError> {
    let checksums_url = raw
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS") || a.name == "SHA256SUMS.txt")
        .map(|a| a.browser_download_url.clone());
    let signature_url = raw
        .assets
        .iter()
        .find(|a| a.name == "SHA256SUMS.sig")
        .map(|a| a.browser_download_url.clone());

    let preferred_zip = format!("cosmodroid-linux-{arch}.zip");
    let preferred_tar = format!("cosmodroid-linux-{arch}.tar.zst");

    let chosen = raw
        .assets
        .iter()
        .find(|a| a.name == preferred_zip)
        .or_else(|| raw.assets.iter().find(|a| a.name == preferred_tar))
        .or_else(|| {
            raw.assets.iter().find(|a| {
                let lower = a.name.to_ascii_lowercase();
                let is_zip = Path::new(&a.name)
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
                lower.contains("linux")
                    && lower.contains(arch)
                    && (is_zip || lower.ends_with(".tar.zst"))
            })
        })
        .ok_or_else(|| UpdaterError::NoCompatibleAsset {
            arch: arch.to_string(),
            tag: raw.tag_name.clone(),
        })?;

    Ok(GitHubReleaseInfo {
        tag_name: raw.tag_name.clone(),
        version: version.to_string(),
        name: raw.name.unwrap_or(raw.tag_name),
        body: raw.body.unwrap_or_default(),
        html_url: raw.html_url,
        published_at: raw.published_at.unwrap_or_default(),
        prerelease: raw.prerelease,
        asset_name: chosen.name.clone(),
        asset_download_url: chosen.browser_download_url.clone(),
        asset_size_bytes: chosen.size,
        checksums_url,
        signature_url,
    })
}

/// Downloads `release`, verifies its `SHA-256` digest (and optional `Ed25519` signature),
/// extracts `CosmoDroid` binaries safely, and atomically installs them into `install_bin_dir`.
pub async fn apply_update(
    client: &Client,
    release: &GitHubReleaseInfo,
    install_bin_dir: &Path,
    public_key_hex: Option<&str>,
) -> Result<UpdateApplyOutcome, UpdaterError> {
    if is_flatpak_sandbox() {
        return Err(UpdaterError::ManagedByFlatpak);
    }

    let stage_dir = std::env::temp_dir().join(format!(
        "cosmodroid-update-{}-{}",
        release.version,
        std::process::id()
    ));
    if stage_dir.exists() {
        let _ = fs::remove_dir_all(&stage_dir);
    }
    fs::create_dir_all(&stage_dir)?;
    let archive_path = stage_dir.join(&release.asset_name);

    let result = apply_update_inner(
        client,
        release,
        &stage_dir,
        &archive_path,
        install_bin_dir,
        public_key_hex,
    )
    .await;

    let _ = fs::remove_dir_all(&stage_dir);
    result
}

async fn apply_update_inner(
    client: &Client,
    release: &GitHubReleaseInfo,
    stage_dir: &Path,
    archive_path: &Path,
    install_bin_dir: &Path,
    public_key_hex: Option<&str>,
) -> Result<UpdateApplyOutcome, UpdaterError> {
    let actual_sha = download_and_hash(client, &release.asset_download_url, archive_path).await?;

    if let Some(sums_url) = &release.checksums_url {
        let sums_bytes = client
            .get(sums_url)
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?;

        if let Some(pk_hex) = public_key_hex
            && let Some(sig_url) = &release.signature_url
        {
            let sig_text = client
                .get(sig_url)
                .send()
                .await?
                .error_for_status()?
                .text()
                .await?;
            verify_ed25519_bytes(&sums_bytes, sig_text.trim(), pk_hex)?;
        }

        let sums_text = String::from_utf8_lossy(&sums_bytes);
        if let Some(expected_sha) = parse_sha256sums(&sums_text, &release.asset_name)
            && expected_sha != actual_sha
        {
            return Err(UpdaterError::ChecksumMismatch {
                asset: release.asset_name.clone(),
                expected: expected_sha,
                actual: actual_sha,
            });
        }
    }

    let extract_dir = stage_dir.join("extracted");
    fs::create_dir_all(&extract_dir)?;

    if Path::new(&release.asset_name)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
    {
        extract_zip_safely(archive_path, &extract_dir)?;
    } else {
        extract_tar_zst_via_cli(archive_path, &extract_dir).await?;
    }

    let updated_binaries = install_extracted_binaries(&extract_dir, install_bin_dir)?;
    if updated_binaries.is_empty() {
        return Err(UpdaterError::EmptyReleaseArchive);
    }

    Ok(UpdateApplyOutcome {
        installed_version: release.version.clone(),
        install_dir: install_bin_dir.to_path_buf(),
        updated_binaries,
        asset_sha256: actual_sha,
        restart_required: true,
    })
}

async fn download_and_hash(
    client: &Client,
    url: &str,
    dest: &Path,
) -> Result<String, UpdaterError> {
    let resp = client.get(url).send().await?.error_for_status()?;
    let mut stream = resp.bytes_stream();
    let mut file = File::create(dest)?;
    let mut hasher = Sha256::new();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk?;
        hasher.update(&bytes);
        file.write_all(&bytes)?;
    }
    file.flush()?;
    Ok(hex::encode(hasher.finalize()))
}

fn verify_ed25519_bytes(
    message: &[u8],
    signature_hex: &str,
    public_key_hex: &str,
) -> Result<(), UpdaterError> {
    let pk_bytes = hex::decode(public_key_hex.trim())
        .map_err(|e| UpdaterError::SignatureInvalid(e.to_string()))?;
    let pk_arr: [u8; 32] = pk_bytes
        .try_into()
        .map_err(|_| UpdaterError::SignatureInvalid("public key must be 32 bytes".into()))?;
    let key = VerifyingKey::from_bytes(&pk_arr)
        .map_err(|e| UpdaterError::SignatureInvalid(e.to_string()))?;

    let sig_bytes = hex::decode(signature_hex.trim())
        .map_err(|e| UpdaterError::SignatureInvalid(e.to_string()))?;
    let sig_arr: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| UpdaterError::SignatureInvalid("signature must be 64 bytes".into()))?;
    let sig = Signature::from_bytes(&sig_arr);
    key.verify(message, &sig)
        .map_err(|e| UpdaterError::SignatureInvalid(e.to_string()))
}

fn extract_zip_safely(archive_path: &Path, dest_dir: &Path) -> Result<(), UpdaterError> {
    let file = File::open(archive_path)?;
    let mut zip = ZipArchive::new(file)?;
    for idx in 0..zip.len() {
        let mut entry = zip.by_index(idx)?;
        let entry_name = entry.name()?;
        let rel = validate_relative_archive_path(&entry_name)?;
        let out_path = dest_dir.join(rel);
        if entry.is_dir() {
            fs::create_dir_all(&out_path)?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = File::create(&out_path)?;
            std::io::copy(&mut entry, &mut out)?;
        }
    }
    Ok(())
}

async fn extract_tar_zst_via_cli(archive_path: &Path, dest_dir: &Path) -> Result<(), UpdaterError> {
    let status = Command::new("tar")
        .args(["--zstd", "-xf"])
        .arg(archive_path)
        .arg("-C")
        .arg(dest_dir)
        .status()
        .await?;
    if !status.success() {
        return Err(UpdaterError::Io(std::io::Error::other(format!(
            "tar --zstd extraction failed with status {status}"
        ))));
    }
    Ok(())
}

fn install_extracted_binaries(
    extract_dir: &Path,
    install_bin_dir: &Path,
) -> Result<Vec<String>, UpdaterError> {
    fs::create_dir_all(install_bin_dir)?;
    let mut found = Vec::new();
    collect_and_install_bins(extract_dir, install_bin_dir, &mut found)?;
    found.sort();
    Ok(found)
}

fn collect_and_install_bins(
    dir: &Path,
    install_bin_dir: &Path,
    installed: &mut Vec<String>,
) -> Result<(), UpdaterError> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_and_install_bins(&path, install_bin_dir, installed)?;
            continue;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if !KNOWN_BINARIES.contains(&name) {
            continue;
        }
        let target = install_bin_dir.join(name);
        let staged = install_bin_dir.join(format!(".{name}.update.tmp"));
        let mut src = File::open(&path)?;
        let mut dst = File::create(&staged)?;
        let mut buf = Vec::new();
        src.read_to_end(&mut buf)?;
        dst.write_all(&buf)?;
        dst.flush()?;
        fs::set_permissions(&staged, fs::Permissions::from_mode(0o755))?;
        fs::rename(&staged, &target)?;
        installed.push(name.to_string());
    }
    Ok(())
}

pub(crate) fn validate_relative_archive_path(raw: &str) -> Result<PathBuf, UpdaterError> {
    let path = Path::new(raw);
    if path.is_absolute() {
        return Err(UpdaterError::UnsafeArchivePath(raw.to_string()));
    }
    let mut clean = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Normal(seg) => clean.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(UpdaterError::UnsafeArchivePath(raw.to_string()));
            }
        }
    }
    Ok(clean)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use uuid::Uuid;
    use zip::write::SimpleFileOptions;

    #[test]
    fn parses_github_slugs_versions_and_sha256sums() {
        assert_eq!(
            parse_github_repo_slug("https://github.com/alice/cosmodroid.git").unwrap(),
            ("alice", "cosmodroid")
        );
        assert!(parse_github_repo_slug("../evil/repo").is_err());
        assert_eq!(
            parse_release_version("v1.2.3").unwrap(),
            Version::new(1, 2, 3)
        );
        let sums = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  cosmodroid-linux-x86_64.zip\n";
        assert_eq!(
            parse_sha256sums(sums, "cosmodroid-linux-x86_64.zip").as_deref(),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
    }

    async fn start_mock_github(
        release_json: String,
        asset_bytes: Vec<u8>,
        sums_text: String,
    ) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            for _ in 0..8 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let (ctype, body): (&str, Vec<u8>) = if first_line.contains("/releases/latest") {
                    ("application/json", release_json.as_bytes().to_vec())
                } else if first_line.contains("/SHA256SUMS") {
                    ("text/plain", sums_text.as_bytes().to_vec())
                } else {
                    ("application/zip", asset_bytes.clone())
                };
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(header.as_bytes()).await;
                let _ = sock.write_all(&body).await;
            }
        });
        format!("http://{addr}")
    }

    fn make_release_zip(bin_payload: &[u8]) -> Vec<u8> {
        let cursor = std::io::Cursor::new(Vec::new());
        let mut writer = zip::ZipWriter::new(cursor);
        let opts = SimpleFileOptions::default();
        writer.start_file("bin/cosmodroid", opts).unwrap();
        writer.write_all(bin_payload).unwrap();
        writer.start_file("bin/cosmodroid-daemon", opts).unwrap();
        writer.write_all(bin_payload).unwrap();
        writer.finish().unwrap().into_inner()
    }

    #[tokio::test]
    async fn checks_downloads_verifies_sha256_and_atomically_installs_github_release() {
        let arch = std::env::consts::ARCH;
        let asset_name = format!("cosmodroid-linux-{arch}.zip");
        let zip_bytes = make_release_zip(b"#!/bin/sh\necho v1.1.0\n");
        let good_sha = hex::encode(Sha256::digest(&zip_bytes));

        // Spawn clean mock with exact URLs
        let listener2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr2 = listener2.local_addr().unwrap();
        let origin = format!("http://{addr2}");
        let release_json = serde_json::json!({
            "tag_name": "v1.1.0",
            "name": "CosmoDroid v1.1.0",
            "body": "Bugfixes & faster Venus frame pacing",
            "html_url": "https://github.com/demo/cosmodroid/releases/tag/v1.1.0",
            "published_at": "2026-12-29T00:00:00Z",
            "draft": false,
            "prerelease": false,
            "assets": [
                {
                    "name": asset_name,
                    "browser_download_url": format!("{origin}/download/{asset_name}"),
                    "size": zip_bytes.len()
                },
                {
                    "name": "SHA256SUMS",
                    "browser_download_url": format!("{origin}/download/SHA256SUMS"),
                    "size": 90
                }
            ]
        })
        .to_string();
        let sums = format!("{good_sha}  {asset_name}\n");
        let zip_clone = zip_bytes.clone();
        tokio::spawn(async move {
            for _ in 0..6 {
                let Ok((mut sock, _)) = listener2.accept().await else {
                    break;
                };
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let first = String::from_utf8_lossy(&buf[..n])
                    .lines()
                    .next()
                    .unwrap_or("")
                    .to_string();
                let body = if first.contains("/releases/latest") {
                    release_json.as_bytes().to_vec()
                } else if first.contains("SHA256SUMS") {
                    sums.as_bytes().to_vec()
                } else {
                    zip_clone.clone()
                };
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(hdr.as_bytes()).await;
                let _ = sock.write_all(&body).await;
            }
        });

        let client = build_github_client().unwrap();
        let source = UpdateSource {
            github_repo: "demo/cosmodroid".into(),
            api_base_url: origin,
            include_prereleases: false,
        };
        let check = check_for_updates(&client, &source, "1.0.0").await.unwrap();
        assert!(check.update_available);
        assert_eq!(check.latest_version, "1.1.0");

        let install_dir = std::env::temp_dir().join(format!("cd-upd-{}", Uuid::new_v4()));
        let outcome = apply_update(&client, check.release.as_ref().unwrap(), &install_dir, None)
            .await
            .unwrap();
        assert_eq!(outcome.installed_version, "1.1.0");
        assert_eq!(outcome.asset_sha256, good_sha);
        assert_eq!(
            outcome.updated_binaries,
            vec!["cosmodroid", "cosmodroid-daemon"]
        );
        assert!(install_dir.join("cosmodroid").is_file());
        let mode = fs::metadata(install_dir.join("cosmodroid"))
            .unwrap()
            .permissions()
            .mode();
        assert_ne!(mode & 0o111, 0);

        // Tampered checksum must be rejected
        let mut tampered = check.release.unwrap();
        let bad_sums_origin = start_mock_github(
            String::new(),
            zip_bytes,
            format!("{}  {asset_name}\n", "f".repeat(64)),
        )
        .await;
        tampered.asset_download_url = format!("{bad_sums_origin}/asset.zip");
        tampered.checksums_url = Some(format!("{bad_sums_origin}/SHA256SUMS"));
        let err = apply_update(&client, &tampered, &install_dir, None)
            .await
            .unwrap_err();
        assert!(matches!(err, UpdaterError::ChecksumMismatch { .. }));

        let _ = fs::remove_dir_all(&install_dir);
    }
}
