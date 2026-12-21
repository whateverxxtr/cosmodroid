//! Live multi-source store search and one-click app installation for [`Orchestrator`].
//!
//! Coordinates [`StoreAggregator`] search, verified download staging, `.xapk`/`.apkm`/`.apks`
//! unpacking, guest-agent `PackageInstaller` RPC streaming, and automatic COSMIC `.desktop`
//! shortcut generation.

use std::path::{Path, PathBuf};

use cosmodroid_core::{AndroidAbi, AppShortcutSpec, write_app_shortcut};
use cosmodroid_proto::{DaemonEvent, DaemonResponse, StoreSearchSummary};
use cosmodroid_store::{
    StoreSource, compatibility_badge_code, is_bundle_archive, unpack_package_bundle,
};
use tracing::warn;
use uuid::Uuid;

use crate::Orchestrator;

impl Orchestrator {
    pub(crate) async fn handle_search_store(&self, query: &str, limit: usize) -> DaemonResponse {
        let clamped = limit.clamp(1, 50);
        match self.store.search(query, clamped).await {
            Ok(details) => {
                let items = details
                    .into_iter()
                    .map(|item| StoreSearchSummary {
                        package_name: item.package_name,
                        title: item.title,
                        developer: item.developer,
                        rating: item.rating,
                        icon_url: item.icon_url,
                        source: item.source.as_code().to_string(),
                        compatibility: compatibility_badge_code(item.compatibility).to_string(),
                    })
                    .collect();
                DaemonResponse::StoreResults { items }
            }
            Err(err) => DaemonResponse::Error {
                code: "store_search_failed".into(),
                message: err.to_string(),
            },
        }
    }

    pub(crate) async fn handle_install_store_app(
        &self,
        instance_id: &str,
        package_name: String,
        source_hint: &str,
    ) -> DaemonResponse {
        let Ok(uuid) = Uuid::parse_str(instance_id) else {
            return crate::invalid_uuid(instance_id);
        };

        let instance = match self.repo.get_instance(uuid) {
            Ok(cfg) => cfg,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "not_found".into(),
                    message: err.to_string(),
                };
            }
        };

        let preferred_source = StoreSource::from_source_hint(source_hint);
        let preferred_abi = instance
            .device_profile
            .supported_abis
            .first()
            .copied()
            .unwrap_or(AndroidAbi::X86_64);

        self.emit_install_progress(instance_id, &package_name, 5, "resolving_store_assets");

        let app_meta = self
            .store
            .details(&package_name, preferred_source)
            .await
            .ok();
        let (_resolved_source, assets) = match self
            .store
            .resolve_download(&package_name, preferred_source, preferred_abi)
            .await
        {
            Ok(pair) => pair,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "store_resolve_failed".into(),
                    message: err.to_string(),
                };
            }
        };

        let staging_dir = self
            .paths
            .downloads_dir()
            .join("store-staging")
            .join(format!(
                "{}-{}",
                sanitize_dir_name(&package_name),
                Uuid::new_v4()
            ));

        let events_tx = self.events.clone();
        let inst_owned = instance_id.to_string();
        let pkg_owned = package_name.clone();

        let staged_paths = match self
            .store
            .download_assets_to_staging(&assets, &staging_dir, move |prog| {
                let pct = compute_download_percent(
                    prog.asset_index,
                    prog.asset_count,
                    prog.downloaded_bytes,
                    prog.total_bytes,
                );
                let _ = events_tx.send(DaemonEvent::AppInstallProgress {
                    instance_id: inst_owned.clone(),
                    package_name: pkg_owned.clone(),
                    percent: pct,
                    stage: format!("downloading:{}", prog.filename),
                });
            })
            .await
        {
            Ok(paths) => paths,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "store_download_failed".into(),
                    message: err.to_string(),
                };
            }
        };

        let staged_strings: Vec<String> = staged_paths
            .iter()
            .map(|p| p.display().to_string())
            .collect();

        let response = self
            .handle_install_local_apk(instance_id, package_name.clone(), staged_strings, true)
            .await;

        if response == DaemonResponse::Ok {
            let title = app_meta
                .as_ref()
                .map_or_else(|| package_name.clone(), |m| m.title.clone());
            let summary = app_meta
                .as_ref()
                .map(|m| m.summary.clone())
                .filter(|s| !s.trim().is_empty());
            self.maybe_create_desktop_shortcut(uuid, &package_name, &title, summary);
        }

        response
    }

    pub(crate) fn expand_bundle_inputs(
        &self,
        raw_paths: Vec<String>,
    ) -> Result<Vec<String>, (String, String)> {
        let mut expanded = Vec::with_capacity(raw_paths.len());

        for raw in raw_paths {
            let p = Path::new(&raw);
            if is_bundle_archive(p) && p.is_file() {
                let unpack_dir = self
                    .paths
                    .downloads_dir()
                    .join("unpacked")
                    .join(Uuid::new_v4().to_string());
                let unpacked = unpack_package_bundle(p, &unpack_dir)
                    .map_err(|err| ("bundle_unpack_failed".into(), err.to_string()))?;
                for apk in unpacked.apk_paths {
                    expanded.push(apk.display().to_string());
                }
                for obb in unpacked.obb_paths {
                    expanded.push(obb.display().to_string());
                }
            } else {
                expanded.push(raw);
            }
        }

        Ok(expanded)
    }

    fn maybe_create_desktop_shortcut(
        &self,
        instance_id: Uuid,
        package_name: &str,
        title: &str,
        summary: Option<String>,
    ) {
        let create_shortcuts = self
            .repo
            .load_global_config()
            .map_or(true, |cfg| cfg.create_desktop_shortcuts_on_install);
        if !create_shortcuts {
            return;
        }
        let Some(apps_dir) = &self.applications_dir else {
            return;
        };

        let spec = AppShortcutSpec {
            instance_id,
            package_name: package_name.to_string(),
            title: title.to_string(),
            summary,
            icon_path: None,
            is_game: false,
            single_window: false,
        };

        if let Err(err) = write_app_shortcut(apps_dir, &spec) {
            warn!(
                package = package_name,
                dir = %apps_dir.display(),
                error = %err,
                "failed creating COSMIC .desktop shortcut"
            );
        }
    }

    fn emit_install_progress(
        &self,
        instance_id: &str,
        package_name: &str,
        percent: u8,
        stage: &str,
    ) {
        let _ = self.events.send(DaemonEvent::AppInstallProgress {
            instance_id: instance_id.to_string(),
            package_name: package_name.to_string(),
            percent,
            stage: stage.to_string(),
        });
    }
}

fn compute_download_percent(
    asset_index: usize,
    asset_count: usize,
    downloaded_bytes: u64,
    total_bytes: u64,
) -> u8 {
    let count = asset_count.max(1) as u64;
    let file_fraction = downloaded_bytes
        .saturating_mul(100)
        .checked_div(total_bytes)
        .map_or(100, |v| v.min(100));
    let overall_0_to_100 = ((asset_index as u64).saturating_mul(100) + file_fraction) / count;
    // Map download phase into 10..=60% so guest pm installation occupies 60..=100%
    let scaled = 10 + (overall_0_to_100 / 2);
    u8::try_from(scaled.min(60)).unwrap_or(60)
}

fn sanitize_dir_name(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Resolves the default directory where COSMIC `.desktop` app launchers should be written.
pub(crate) fn default_applications_dir() -> Option<PathBuf> {
    cosmodroid_core::user_applications_dir().ok()
}
