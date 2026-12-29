//! Phase 8 daemon handlers: GitHub Releases self-updater (`CheckSelfUpdate`,
//! `ApplySelfUpdate`) and privacy-redacted diagnostic bundle export (`ExportSupportBundle`).

use std::path::PathBuf;

use chrono::Utc;
use cosmodroid_proto::{
    AppUpdateAppliedInfo, AppUpdateCheckInfo, DaemonEvent, DaemonRequest, DaemonResponse,
    SupportBundleInfo,
};
use cosmodroid_updater::{
    UpdateSource, apply_update, build_github_client, check_for_updates, detect_install_bin_dir,
    export_support_bundle, is_flatpak_sandbox,
};

use crate::Orchestrator;

impl Orchestrator {
    pub(crate) async fn handle_phase8_request(&self, request: DaemonRequest) -> DaemonResponse {
        match request {
            DaemonRequest::CheckSelfUpdate {
                repo_override,
                include_prereleases,
            } => {
                self.handle_check_self_update(repo_override.as_deref(), include_prereleases)
                    .await
            }
            DaemonRequest::ApplySelfUpdate {
                repo_override,
                include_prereleases,
                force,
            } => {
                self.handle_apply_self_update(repo_override.as_deref(), include_prereleases, force)
                    .await
            }
            DaemonRequest::ExportSupportBundle { output_path } => {
                self.handle_export_support_bundle(output_path.as_deref())
            }
            _ => DaemonResponse::Error {
                code: "unsupported_request".into(),
                message: "unhandled daemon request".into(),
            },
        }
    }

    fn resolve_update_source(
        &self,
        repo_override: Option<&str>,
        include_prereleases: bool,
    ) -> UpdateSource {
        let global = self.repo.load_global_config().unwrap_or_default();
        let repo = repo_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map_or(global.github_repo, ToOwned::to_owned);
        let mut source = UpdateSource::github(repo);
        source.include_prereleases = include_prereleases;
        if let Ok(base) = std::env::var("COSMODROID_GITHUB_API_URL")
            && !base.trim().is_empty()
        {
            source.api_base_url = base.trim().to_string();
        }
        source
    }

    async fn handle_check_self_update(
        &self,
        repo_override: Option<&str>,
        include_prereleases: bool,
    ) -> DaemonResponse {
        let client = match build_github_client() {
            Ok(c) => c,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "updater_client_error".into(),
                    message: err.to_string(),
                };
            }
        };
        let source = self.resolve_update_source(repo_override, include_prereleases);
        let current = cosmodroid_core::APP_VERSION;

        match check_for_updates(&client, &source, current).await {
            Ok(result) => {
                if result.update_available
                    && let Some(rel) = result.release.as_ref()
                {
                    let _ = self.events.send(DaemonEvent::AppUpdateAvailable {
                        current_version: result.current_version.clone(),
                        latest_version: result.latest_version.clone(),
                        html_url: rel.html_url.clone(),
                    });
                }
                let release = result.release.as_ref();
                DaemonResponse::SelfUpdateCheck {
                    info: Box::new(AppUpdateCheckInfo {
                        github_repo: result.repo,
                        current_version: result.current_version,
                        latest_version: result.latest_version,
                        update_available: result.update_available,
                        flatpak_sandbox: result.managed_by_flatpak,
                        release_tag: release.map(|r| r.tag_name.clone()),
                        release_name: release.map(|r| r.name.clone()),
                        release_notes: release.map(|r| r.body.clone()),
                        html_url: release.map(|r| r.html_url.clone()),
                        asset_name: release.map(|r| r.asset_name.clone()),
                        asset_size_bytes: release.map(|r| r.asset_size_bytes),
                        checksums_available: release.is_some_and(|r| r.checksums_url.is_some()),
                    }),
                }
            }
            Err(err) => DaemonResponse::Error {
                code: "update_check_failed".into(),
                message: err.to_string(),
            },
        }
    }

    async fn handle_apply_self_update(
        &self,
        repo_override: Option<&str>,
        include_prereleases: bool,
        force: bool,
    ) -> DaemonResponse {
        if is_flatpak_sandbox() {
            return DaemonResponse::Error {
                code: "flatpak_managed".into(),
                message: "CosmoDroid is running inside Flatpak; update via COSMIC Store or `flatpak update io.github.cosmodroid.CosmoDroid`.".into(),
            };
        }

        let client = match build_github_client() {
            Ok(c) => c,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "updater_client_error".into(),
                    message: err.to_string(),
                };
            }
        };
        let source = self.resolve_update_source(repo_override, include_prereleases);
        let current = cosmodroid_core::APP_VERSION;

        let check = match check_for_updates(&client, &source, current).await {
            Ok(res) => res,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "update_check_failed".into(),
                    message: err.to_string(),
                };
            }
        };

        if !check.update_available && !force {
            return DaemonResponse::Error {
                code: "already_up_to_date".into(),
                message: format!(
                    "CosmoDroid v{} is already up to date (latest: v{}).",
                    check.current_version, check.latest_version
                ),
            };
        }

        let Some(release) = check.release else {
            return DaemonResponse::Error {
                code: "no_release_asset".into(),
                message: "GitHub release metadata did not contain a downloadable asset.".into(),
            };
        };

        let install_dir = detect_install_bin_dir();

        let pubkey_hex = std::env::var("COSMODROID_RELEASE_PUBKEY_HEX")
            .ok()
            .filter(|v| !v.trim().is_empty());

        match apply_update(&client, &release, &install_dir, pubkey_hex.as_deref()).await {
            Ok(outcome) => DaemonResponse::SelfUpdateApplied {
                outcome: AppUpdateAppliedInfo {
                    installed_version: outcome.installed_version,
                    install_dir: outcome.install_dir.display().to_string(),
                    updated_binaries: outcome.updated_binaries,
                    asset_sha256: outcome.asset_sha256,
                    signature_verified: pubkey_hex.is_some(),
                },
            },
            Err(err) => DaemonResponse::Error {
                code: "update_apply_failed".into(),
                message: err.to_string(),
            },
        }
    }

    fn handle_export_support_bundle(&self, output_path: Option<&str>) -> DaemonResponse {
        let dest = output_path.map_or_else(
            || {
                let ts = Utc::now().format("%Y%m%d-%H%M%S");
                self.paths
                    .cache_dir
                    .join(format!("cosmodroid-support-{ts}.zip"))
            },
            PathBuf::from,
        );

        match export_support_bundle(&self.paths, &self.host_report, &dest) {
            Ok(summary) => DaemonResponse::SupportBundleExported {
                summary: SupportBundleInfo {
                    output_path: summary.output_path.display().to_string(),
                    file_count: summary.file_count,
                    size_bytes: summary.size_bytes,
                    excluded_secrets: summary.excluded_secrets,
                },
            },
            Err(err) => DaemonResponse::Error {
                code: "support_bundle_failed".into(),
                message: err.to_string(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;

    use cosmodroid_core::{ConfigRepository, CosmoDroidPaths};
    use cosmodroid_doctor::run_diagnostics;
    use cosmodroid_hypervisor::QemuBackend;
    use cosmodroid_image::HttpImageManager;
    use cosmodroid_proto::{DaemonRequest, DaemonResponse};
    use uuid::Uuid;

    use crate::Orchestrator;

    #[tokio::test]
    async fn daemon_exports_redacted_support_bundle() {
        let root = std::env::temp_dir().join(format!("cd-daemon-p8-{}", Uuid::new_v4()));
        let paths = CosmoDroidPaths {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            cache_dir: root.join("cache"),
            runtime_dir: root.join("runtime"),
        };
        paths.ensure_all().unwrap();
        fs::write(
            paths.config_dir.join("play_session.json"),
            r#"{"auth_token":"must-not-appear"}"#,
        )
        .unwrap();

        let repo = ConfigRepository::new(paths.clone());
        let images = HttpImageManager::new(paths.clone()).unwrap();
        let orch = Orchestrator::with_components(
            paths.clone(),
            repo,
            Arc::new(QemuBackend::default()),
            images,
            run_diagnostics(),
        );

        let bundle_path = root.join("diag.zip");
        let resp = orch
            .handle_request(DaemonRequest::ExportSupportBundle {
                output_path: Some(bundle_path.display().to_string()),
            })
            .await;

        match resp {
            DaemonResponse::SupportBundleExported { summary } => {
                assert!(bundle_path.is_file());
                assert!(summary.size_bytes > 0);
                assert!(summary.file_count >= 3);
                assert!(
                    summary
                        .excluded_secrets
                        .iter()
                        .any(|f| f.contains("play_session"))
                );
            }
            other => panic!("expected SupportBundleExported, got {other:?}"),
        }

        let _ = fs::remove_dir_all(&root);
    }
}
