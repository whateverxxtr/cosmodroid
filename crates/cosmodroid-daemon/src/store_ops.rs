//! Live multi-source store search, rich app details, icon caching, update checking,
//! Google Play session management, one-click installation, and clean uninstallation.

use std::path::{Path, PathBuf};

use cosmodroid_core::{AndroidAbi, AppShortcutSpec, remove_app_shortcut, write_app_shortcut};
use cosmodroid_proto::{
    AppUpdateInfo, DaemonEvent, DaemonResponse, GuestRequest, GuestResponse, StoreDetailsInfo,
    StoreSearchSummary,
};
use cosmodroid_store::{
    PlayAuthSession, StoreSource, compatibility_badge_code, is_bundle_archive,
    unpack_package_bundle,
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
                    .map(|item| {
                        let cached_icon_path = self
                            .icons
                            .existing_icon_path(&item.package_name)
                            .map(|p| p.display().to_string());
                        StoreSearchSummary {
                            package_name: item.package_name,
                            title: item.title,
                            developer: item.developer,
                            summary: item.summary,
                            rating: item.rating,
                            icon_url: item.icon_url,
                            cached_icon_path,
                            source: item.source.as_code().to_string(),
                            compatibility: compatibility_badge_code(item.compatibility).to_string(),
                        }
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

    pub(crate) async fn handle_get_store_details(
        &self,
        package_name: &str,
        source_hint: &str,
    ) -> DaemonResponse {
        let preferred_source = StoreSource::from_source_hint(source_hint);
        let detail = match self.store.details(package_name, preferred_source).await {
            Ok(d) => d,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "store_details_failed".into(),
                    message: err.to_string(),
                };
            }
        };

        let cached_icon_path = self
            .cache_icon_best_effort(&detail.package_name, detail.icon_url.as_deref())
            .await
            .map(|p| p.display().to_string());
        let compat = self.store.compatibility_for(&detail.package_name);

        DaemonResponse::StoreDetails {
            details: Box::new(StoreDetailsInfo {
                package_name: detail.package_name,
                title: detail.title,
                developer: detail.developer,
                summary: detail.summary,
                description: detail.description,
                version_name: detail.version_name,
                version_code: detail.version_code,
                rating: detail.rating,
                icon_url: detail.icon_url,
                cached_icon_path,
                screenshot_urls: detail.screenshot_urls,
                download_size_bytes: detail.download_size_bytes,
                available_abis: detail
                    .available_abis
                    .into_iter()
                    .map(|a| a.as_android_str().to_string())
                    .collect(),
                source: detail.source.as_code().to_string(),
                compatibility: compatibility_badge_code(compat.badge).to_string(),
                compatibility_note: compat.note,
                recommended_gpu: compat.recommended_gpu,
            }),
        }
    }

    pub(crate) async fn handle_check_app_updates(&self, instance_id: &str) -> DaemonResponse {
        let installed = match self.connect_guest(instance_id).await {
            Ok((mut client, _)) => match client.list_installed_apps(false).await {
                Ok(apps) => apps,
                Err(err) => {
                    return DaemonResponse::Error {
                        code: "guest_rpc_failed".into(),
                        message: err.to_string(),
                    };
                }
            },
            Err((code, message)) => {
                if code == "guest_unreachable"
                    && let Some((port, _)) = self.resolve_adb_fallback_port(instance_id).await
                {
                    match crate::adb_bridge::list_installed_apps(port, false).await {
                        Ok(apps) => apps,
                        Err((adb_code, adb_msg)) => {
                            return DaemonResponse::Error {
                                code: adb_code,
                                message: adb_msg,
                            };
                        }
                    }
                } else {
                    return DaemonResponse::Error { code, message };
                }
            }
        };

        let query_list: Vec<(String, i64)> = installed
            .into_iter()
            .map(|a| (a.package_name, a.version_code))
            .collect();

        let updates = self
            .store
            .check_updates(&query_list)
            .await
            .into_iter()
            .map(|u| AppUpdateInfo {
                package_name: u.package_name,
                title: u.title,
                installed_version_code: u.installed_version_code,
                available_version_code: u.available_version_code,
                available_version_name: u.available_version_name,
                source: u.source.as_code().to_string(),
            })
            .collect();

        DaemonResponse::AppUpdates { updates }
    }

    pub(crate) async fn handle_uninstall_app(
        &self,
        instance_id: &str,
        package_name: String,
    ) -> DaemonResponse {
        match self.connect_guest(instance_id).await {
            Ok((mut client, _)) => {
                match client
                    .call(GuestRequest::UninstallPackage {
                        package_name: package_name.clone(),
                    })
                    .await
                {
                    Ok(GuestResponse::Ok) => {
                        self.remove_shortcut_best_effort(&package_name);
                        DaemonResponse::Ok
                    }
                    Ok(GuestResponse::Error { code, message }) => {
                        DaemonResponse::Error { code, message }
                    }
                    Ok(_) => DaemonResponse::Error {
                        code: "unexpected_reply".into(),
                        message: "unexpected reply from guest agent".into(),
                    },
                    Err(err) => DaemonResponse::Error {
                        code: "guest_rpc_failed".into(),
                        message: err.to_string(),
                    },
                }
            }
            Err((code, message)) => {
                if code == "guest_unreachable"
                    && let Some((port, _)) = self.resolve_adb_fallback_port(instance_id).await
                {
                    return match crate::adb_bridge::uninstall_package(port, &package_name).await {
                        Ok(()) => {
                            self.remove_shortcut_best_effort(&package_name);
                            DaemonResponse::Ok
                        }
                        Err((adb_code, adb_msg)) => DaemonResponse::Error {
                            code: adb_code,
                            message: adb_msg,
                        },
                    };
                }
                DaemonResponse::Error { code, message }
            }
        }
    }

    fn remove_shortcut_best_effort(&self, package_name: &str) {
        if let Some(apps_dir) = &self.applications_dir
            && let Err(err) = remove_app_shortcut(apps_dir, package_name)
        {
            warn!(package = package_name, error = %err, "failed removing .desktop shortcut");
        }
    }

    pub(crate) async fn handle_get_play_auth_status(&self) -> DaemonResponse {
        let cfg_dispenser = self
            .repo
            .load_global_config()
            .ok()
            .and_then(|c| c.play_dispenser_url);

        let session = if let Some(play) = self.store.google_play() {
            play.current_session().await
        } else {
            self.auth_store.load().ok().flatten()
        };

        let dispenser_url = cfg_dispenser.or_else(|| {
            self.store
                .google_play()
                .and_then(|p| p.dispenser_url().map(ToString::to_string))
        });

        match session {
            Some(s) => DaemonResponse::PlayAuthStatus {
                authenticated: true,
                email: Some(s.email),
                is_anonymous: s.is_anonymous,
                dispenser_url,
            },
            None => DaemonResponse::PlayAuthStatus {
                authenticated: false,
                email: None,
                is_anonymous: false,
                dispenser_url,
            },
        }
    }

    pub(crate) async fn handle_authenticate_play_anonymous(
        &self,
        dispenser_url: Option<String>,
    ) -> DaemonResponse {
        let Some(play) = self.store.google_play() else {
            return DaemonResponse::Error {
                code: "play_not_configured".into(),
                message: "Google Play provider is not attached to this daemon".into(),
            };
        };

        let target_url = dispenser_url
            .clone()
            .or_else(|| {
                self.repo
                    .load_global_config()
                    .ok()
                    .and_then(|c| c.play_dispenser_url)
            })
            .or_else(|| play.dispenser_url().map(ToString::to_string));

        let Some(url) = target_url else {
            return DaemonResponse::Error {
                code: "missing_dispenser_url".into(),
                message: "No anonymous token dispenser URL configured. Pass --dispenser-url or set play_dispenser_url in config.ron.".into(),
            };
        };

        match play.authenticate_anonymous_at(&url).await {
            Ok(session) => {
                if let Err(err) = self.auth_store.save(&session) {
                    warn!(error = %err, "failed persisting anonymous play session");
                }
                if let Some(custom_url) = dispenser_url
                    && let Ok(mut cfg) = self.repo.load_global_config()
                {
                    cfg.play_dispenser_url = Some(custom_url);
                    let _ = self.repo.save_global_config(&cfg);
                }
                DaemonResponse::PlayAuthStatus {
                    authenticated: true,
                    email: Some(session.email),
                    is_anonymous: true,
                    dispenser_url: Some(url),
                }
            }
            Err(err) => DaemonResponse::Error {
                code: "play_auth_failed".into(),
                message: err.to_string(),
            },
        }
    }

    pub(crate) async fn handle_set_play_session(
        &self,
        email: String,
        auth_token: String,
        gsf_id: String,
    ) -> DaemonResponse {
        let session = PlayAuthSession {
            email: email.clone(),
            auth_token,
            gsf_id,
            device_checkin_consistency_token: None,
            is_anonymous: false,
        };
        if let Some(play) = self.store.google_play() {
            play.set_session(session.clone()).await;
        }
        if let Err(err) = self.auth_store.save(&session) {
            return DaemonResponse::Error {
                code: "auth_save_failed".into(),
                message: err.to_string(),
            };
        }
        DaemonResponse::PlayAuthStatus {
            authenticated: true,
            email: Some(email),
            is_anonymous: false,
            dispenser_url: self
                .repo
                .load_global_config()
                .ok()
                .and_then(|c| c.play_dispenser_url),
        }
    }

    pub(crate) async fn handle_clear_play_session(&self) -> DaemonResponse {
        if let Some(play) = self.store.google_play() {
            play.clear_session().await;
        }
        match self.auth_store.clear() {
            Ok(_) => DaemonResponse::Ok,
            Err(err) => DaemonResponse::Error {
                code: "auth_clear_failed".into(),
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

        let staged_paths = match self
            .download_store_assets_with_events(instance_id, &package_name, &assets)
            .await
        {
            Ok(paths) => paths,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "store_download_failed".into(),
                    message: err,
                };
            }
        };

        let cached_icon = self
            .cache_icon_best_effort(
                &package_name,
                app_meta.as_ref().and_then(|m| m.icon_url.as_deref()),
            )
            .await;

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
            self.maybe_create_desktop_shortcut(uuid, &package_name, &title, summary, cached_icon);
        }

        response
    }

    async fn download_store_assets_with_events(
        &self,
        instance_id: &str,
        package_name: &str,
        assets: &[cosmodroid_store::DownloadAsset],
    ) -> Result<Vec<PathBuf>, String> {
        let staging_dir = self
            .paths
            .downloads_dir()
            .join("store-staging")
            .join(format!(
                "{}-{}",
                sanitize_dir_name(package_name),
                Uuid::new_v4()
            ));
        let events_tx = self.events.clone();
        let inst_owned = instance_id.to_string();
        let pkg_owned = package_name.to_string();

        self.store
            .download_assets_to_staging(assets, &staging_dir, move |prog| {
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
            .map_err(|err| err.to_string())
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

    async fn cache_icon_best_effort(
        &self,
        package_name: &str,
        icon_url: Option<&str>,
    ) -> Option<PathBuf> {
        if let Some(existing) = self.icons.existing_icon_path(package_name) {
            return Some(existing);
        }
        let url = icon_url?;
        self.icons.ensure_icon(package_name, url).await.ok()
    }

    fn maybe_create_desktop_shortcut(
        &self,
        instance_id: Uuid,
        package_name: &str,
        title: &str,
        summary: Option<String>,
        icon_path: Option<PathBuf>,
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
            icon_path,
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
