//! Modular `EROFS` overlay management and offline image import handlers for [`Orchestrator`].

use std::path::Path;

use cosmodroid_image::{
    OverlayInstallSpec, import_offline_bundle, overlay_kind_code, parse_overlay_kind,
};
use cosmodroid_proto::{DaemonResponse, OverlaySummary};

use crate::Orchestrator;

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
