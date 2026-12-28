//! Modular `EROFS` overlay, offline image bundle, image lifecycle (`updates`/`remove`/`prune`),
//! and `CoW` instance clone / factory-reset handlers for [`Orchestrator`].

use std::collections::HashSet;
use std::path::Path;

use chrono::Utc;
use cosmodroid_core::{ImageChannel, InstanceState};
use cosmodroid_hypervisor::clone_userdata_cow;
use cosmodroid_image::{
    OverlayInstallSpec, export_offline_bundle, import_offline_bundle, overlay_kind_code,
    parse_overlay_kind,
};
use cosmodroid_proto::{DaemonResponse, ImageUpdateSummary, OverlaySummary};
use uuid::Uuid;

use crate::{Orchestrator, invalid_uuid, to_summary};

impl Orchestrator {
    pub(crate) async fn handle_import_offline_image(&self, bundle_dir: &str) -> DaemonResponse {
        match import_offline_bundle(&self.paths, Path::new(bundle_dir)).await {
            Ok(_) => DaemonResponse::Ok,
            Err(err) => DaemonResponse::Error {
                code: "offline_import_failed".into(),
                message: err.to_string(),
            },
        }
    }

    pub(crate) async fn handle_export_offline_image(
        &self,
        image_id: &str,
        out_dir: &str,
        compress_zstd: bool,
    ) -> DaemonResponse {
        match export_offline_bundle(&self.paths, image_id, Path::new(out_dir), compress_zstd, 6)
            .await
        {
            Ok(_) => DaemonResponse::Ok,
            Err(err) => DaemonResponse::Error {
                code: "offline_export_failed".into(),
                message: err.to_string(),
            },
        }
    }

    pub(crate) async fn handle_check_image_updates(
        &self,
        channel_override: Option<&str>,
    ) -> DaemonResponse {
        let channel = if let Some(raw) = channel_override {
            match ImageChannel::parse(raw) {
                Some(ch) => ch,
                None => {
                    return DaemonResponse::Error {
                        code: "invalid_channel".into(),
                        message: format!(
                            "unknown image channel '{raw}' (expected stable, beta, or nightly)"
                        ),
                    };
                }
            }
        } else {
            self.repo
                .load_global_config()
                .map_or(ImageChannel::Stable, |g| g.image_channel)
        };

        match self.images.check_image_updates(channel).await {
            Ok(items) => {
                let updates = items
                    .into_iter()
                    .map(|u| ImageUpdateSummary {
                        image_id: u.image_id,
                        installed_version: u.installed_version.to_string(),
                        available_version: u.available_version.to_string(),
                        channel: u.channel.as_str().to_string(),
                        changed_artifacts: u.changed_artifacts,
                        incremental_download_bytes: u.incremental_download_bytes,
                    })
                    .collect();
                DaemonResponse::ImageUpdates { updates }
            }
            Err(err) => DaemonResponse::Error {
                code: "image_update_check_failed".into(),
                message: err.to_string(),
            },
        }
    }

    pub(crate) fn handle_remove_image(&self, image_id: &str) -> DaemonResponse {
        let instances = match self.repo.list_instances() {
            Ok(list) => list,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "storage_error".into(),
                    message: err.to_string(),
                };
            }
        };

        let referencing: Vec<String> = instances
            .into_iter()
            .filter(|inst| inst.image_id == image_id)
            .map(|inst| inst.name)
            .collect();
        if !referencing.is_empty() {
            return DaemonResponse::Error {
                code: "image_in_use".into(),
                message: format!(
                    "image '{image_id}' is still referenced by instance(s): {}",
                    referencing.join(", ")
                ),
            };
        }

        match self.images.remove_image(image_id) {
            Ok(true) => DaemonResponse::Ok,
            Ok(false) => DaemonResponse::Error {
                code: "image_not_found".into(),
                message: format!("image '{image_id}' is not installed locally"),
            },
            Err(err) => DaemonResponse::Error {
                code: "image_remove_failed".into(),
                message: err.to_string(),
            },
        }
    }

    pub(crate) fn handle_prune_images(&self) -> DaemonResponse {
        let in_use: HashSet<String> = self
            .repo
            .list_instances()
            .unwrap_or_default()
            .into_iter()
            .map(|inst| inst.image_id)
            .collect();

        let installed = match self.images.list_installed_manifests() {
            Ok(list) => list,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "image_list_failed".into(),
                    message: err.to_string(),
                };
            }
        };

        let mut removed_ids = Vec::new();
        for manifest in installed {
            if !in_use.contains(&manifest.id)
                && matches!(self.images.remove_image(&manifest.id), Ok(true))
            {
                removed_ids.push(manifest.id);
            }
        }
        DaemonResponse::PrunedImages { removed_ids }
    }

    pub(crate) async fn handle_clone_instance(
        &self,
        source_id: &str,
        new_name: String,
    ) -> DaemonResponse {
        let Ok(src_uuid) = Uuid::parse_str(source_id) else {
            return invalid_uuid(source_id);
        };
        let source = match self.repo.get_instance(src_uuid) {
            Ok(cfg) => cfg,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "not_found".into(),
                    message: err.to_string(),
                };
            }
        };
        let cid = match self.repo.allocate_next_vsock_cid() {
            Ok(cid) => cid,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "cid_allocation_failed".into(),
                    message: err.to_string(),
                };
            }
        };

        let mut cloned = source.clone();
        cloned.id = Uuid::new_v4();
        cloned.name = if new_name.trim().is_empty() {
            format!("{} (Klon)", source.name)
        } else {
            new_name.trim().to_string()
        };
        cloned.vsock_cid = cid;
        cloned.created_at = Utc::now();

        if let Err(err) = self.repo.save_instance(&cloned) {
            return DaemonResponse::Error {
                code: "storage_error".into(),
                message: err.to_string(),
            };
        }

        let src_disk = self.paths.instance_dir(src_uuid).join("userdata.qcow2");
        if src_disk.is_file() {
            let dst_disk = self.paths.instance_dir(cloned.id).join("userdata.qcow2");
            if clone_userdata_cow(&src_disk, &dst_disk).await.is_err()
                && let Err(copy_err) = tokio::fs::copy(&src_disk, &dst_disk).await
            {
                let _ = self.repo.delete_instance(cloned.id);
                return DaemonResponse::Error {
                    code: "clone_disk_failed".into(),
                    message: copy_err.to_string(),
                };
            }
        }

        DaemonResponse::InstanceCreated {
            summary: to_summary(&cloned, InstanceState::Stopped, &self.host_report),
        }
    }

    pub(crate) async fn handle_reset_instance(&self, instance_id: &str) -> DaemonResponse {
        let Ok(uuid) = Uuid::parse_str(instance_id) else {
            return invalid_uuid(instance_id);
        };
        if let Err(err) = self.repo.get_instance(uuid) {
            return DaemonResponse::Error {
                code: "not_found".into(),
                message: err.to_string(),
            };
        }

        if matches!(
            self.hypervisor.state(uuid).await,
            Ok(InstanceState::Running | InstanceState::Paused | InstanceState::Starting)
        ) && let Err(err) = self.hypervisor.stop(uuid).await
        {
            return DaemonResponse::Error {
                code: "stop_failed".into(),
                message: err.to_string(),
            };
        }

        let disk = self.paths.instance_dir(uuid).join("userdata.qcow2");
        if disk.exists()
            && let Err(err) = tokio::fs::remove_file(&disk).await
        {
            return DaemonResponse::Error {
                code: "reset_failed".into(),
                message: err.to_string(),
            };
        }

        self.broadcast_state(uuid, "stopped");
        DaemonResponse::Ok
    }

    pub(crate) fn handle_set_instance_overlay_disabled(
        &self,
        instance_id: &str,
        overlay_id: &str,
        disabled: bool,
    ) -> DaemonResponse {
        let Ok(uuid) = Uuid::parse_str(instance_id) else {
            return invalid_uuid(instance_id);
        };
        let mut config = match self.repo.get_instance(uuid) {
            Ok(cfg) => cfg,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "not_found".into(),
                    message: err.to_string(),
                };
            }
        };

        config.disabled_overlays.retain(|id| id != overlay_id);
        if disabled {
            config.disabled_overlays.push(overlay_id.to_string());
            config.disabled_overlays.sort();
        }

        match self.repo.save_instance(&config) {
            Ok(()) => DaemonResponse::Ok,
            Err(err) => DaemonResponse::Error {
                code: "storage_error".into(),
                message: err.to_string(),
            },
        }
    }

    pub(crate) fn handle_list_overlays(&self) -> DaemonResponse {
        match self.overlays.list() {
            Ok(records) => {
                let items = records
                    .into_iter()
                    .map(|r| OverlaySummary {
                        id: r.id,
                        name: r.name,
                        kind: overlay_kind_code(r.kind).to_string(),
                        version: r.version,
                        description: r.description,
                        size_bytes: r.size_bytes,
                        enabled: r.enabled,
                        min_api: r.min_api,
                        max_api: r.max_api,
                    })
                    .collect();
                DaemonResponse::Overlays { items }
            }
            Err(err) => DaemonResponse::Error {
                code: "overlay_list_failed".into(),
                message: err.to_string(),
            },
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn handle_install_overlay(
        &self,
        id: String,
        name: String,
        kind: String,
        version: String,
        description: String,
        source_path_or_url: String,
        expected_sha256: Option<String>,
        min_api: Option<u32>,
        max_api: Option<u32>,
    ) -> DaemonResponse {
        let parsed_kind = match parse_overlay_kind(&kind) {
            Ok(k) => k,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "invalid_overlay_kind".into(),
                    message: err.to_string(),
                };
            }
        };

        let spec = OverlayInstallSpec {
            id,
            name,
            kind: parsed_kind,
            version,
            description,
            expected_sha256,
            enable_on_install: true,
            min_api,
            max_api,
        };

        let result = if source_path_or_url.starts_with("http://")
            || source_path_or_url.starts_with("https://")
        {
            self.overlays
                .install_from_url(&spec, &source_path_or_url)
                .await
        } else {
            self.overlays
                .install_from_local_file(&spec, Path::new(&source_path_or_url))
                .await
        };

        match result {
            Ok(_) => self.handle_list_overlays(),
            Err(err) => DaemonResponse::Error {
                code: "overlay_install_failed".into(),
                message: err.to_string(),
            },
        }
    }

    pub(crate) fn handle_set_overlay_enabled(&self, id: &str, enabled: bool) -> DaemonResponse {
        match self.overlays.set_enabled(id, enabled) {
            Ok(_) => self.handle_list_overlays(),
            Err(err) => DaemonResponse::Error {
                code: "overlay_toggle_failed".into(),
                message: err.to_string(),
            },
        }
    }

    pub(crate) fn handle_remove_overlay(&self, id: &str) -> DaemonResponse {
        match self.overlays.remove(id) {
            Ok(_) => self.handle_list_overlays(),
            Err(err) => DaemonResponse::Error {
                code: "overlay_remove_failed".into(),
                message: err.to_string(),
            },
        }
    }
}
