//! GitHub Releases self-updater, privacy-redacted support bundle generator,
//! profile backup/restore, Linux system setup helper, and host benchmark suite for `CosmoDroid`.

pub mod backup;
pub mod bench;
pub mod github_updater;
pub mod setup;
pub mod support_bundle;

use thiserror::Error;

pub use backup::{BackupManifest, BackupSummary, export_backup, import_backup};
pub use bench::{BenchmarkReport, format_benchmark_markdown, run_host_benchmark};
pub use github_updater::{
    DEFAULT_GITHUB_API_BASE, GitHubReleaseInfo, UpdateApplyOutcome, UpdateCheckResult,
    UpdateSource, apply_update, build_github_client, check_for_updates, detect_install_bin_dir,
    is_flatpak_sandbox, parse_github_repo_slug, parse_release_version, parse_sha256sums,
};
pub use setup::{
    SetupStatus, UserSetupOutcome, apply_user_setup, inspect_setup_status,
    render_privileged_fix_script,
};
pub use support_bundle::{SupportBundleSummary, export_support_bundle, redact_sensitive_text};

/// Errors produced by update, backup, support-bundle, setup, or benchmark operations.
#[derive(Debug, Error)]
pub enum UpdaterError {
    #[error("invalid GitHub repository slug '{0}' (expected 'owner/repo')")]
    InvalidRepoSlug(String),

    #[error("invalid release version tag '{0}': {1}")]
    InvalidVersion(String, String),

    #[error("no compatible Linux release asset found for architecture '{arch}' in release '{tag}'")]
    NoCompatibleAsset { arch: String, tag: String },

    #[error("checksum verification failed for '{asset}': expected {expected}, got {actual}")]
    ChecksumMismatch {
        asset: String,
        expected: String,
        actual: String,
    },

    #[error("Ed25519 signature verification failed: {0}")]
    SignatureInvalid(String),

    #[error(
        "self-update is managed by Flatpak; run `flatpak update io.github.cosmodroid.CosmoDroid`"
    )]
    ManagedByFlatpak,

    #[error("unsafe archive entry path rejected: '{0}'")]
    UnsafeArchivePath(String),

    #[error("archive did not contain any CosmoDroid executables")]
    EmptyReleaseArchive,

    #[error("HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),

    #[error("ZIP archive error: {0}")]
    Zip(#[from] zip::result::ZipError),

    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("core config error: {0}")]
    Core(#[from] cosmodroid_core::CoreError),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
