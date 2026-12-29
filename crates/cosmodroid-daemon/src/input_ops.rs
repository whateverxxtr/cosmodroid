//! Keymapper profile repository, Linux gamepad discovery, per-instance [`KeymapperEngine`]
//! auto-switching, and multi-touch guest forwarding handlers for [`Orchestrator`].

use cosmodroid_input::{GamepadMode, KeymapProfile, KeymapperEngine, enumerate_linux_gamepads};
use cosmodroid_proto::{
    DaemonEvent, DaemonResponse, GamepadInfo, GuestRequest, GuestTouchPoint, KeymapSummary,
};
use uuid::Uuid;

use crate::{Orchestrator, invalid_uuid};

impl Orchestrator {
    pub(crate) fn handle_list_keymap_profiles(&self) -> DaemonResponse {
        match self.keymaps.list_profiles() {
            Ok(profiles) => {
                let items = profiles
                    .into_iter()
                    .map(|p| KeymapSummary {
                        package_name: p.package_name,
                        profile_name: p.profile_name,
                        binding_count: p.bindings.len(),
                        gamepad_mode: gamepad_mode_code(p.gamepad_mode).to_string(),
                    })
                    .collect();
                DaemonResponse::KeymapProfiles { items }
            }
            Err(err) => DaemonResponse::Error {
                code: "keymap_list_failed".into(),
                message: err.to_string(),
            },
        }
    }

    pub(crate) fn handle_get_keymap_profile(&self, package_name: &str) -> DaemonResponse {
        let profile = match self.keymaps.load_profile(package_name) {
            Ok(p) => p,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "keymap_not_found".into(),
                    message: err.to_string(),
                };
            }
        };
        match profile.to_ron_pretty() {
            Ok(profile_ron) => DaemonResponse::KeymapProfileRon {
                package_name: profile.package_name,
                profile_ron,
            },
            Err(err) => DaemonResponse::Error {
                code: "keymap_serialize_failed".into(),
                message: err.to_string(),
            },
        }
    }

    pub(crate) fn handle_save_keymap_profile(&self, profile_ron: &str) -> DaemonResponse {
        let profile = match KeymapProfile::parse_auto(profile_ron) {
            Ok(p) => p,
            Err(err) => {
                return DaemonResponse::Error {
                    code: "invalid_keymap_profile".into(),
                    message: err.to_string(),
                };
            }
        };
        if let Err(err) = self.keymaps.save_profile(&profile) {
            return DaemonResponse::Error {
                code: "keymap_save_failed".into(),
                message: err.to_string(),
            };
        }
        self.handle_list_keymap_profiles()
    }

    pub(crate) fn handle_delete_keymap_profile(&self, package_name: &str) -> DaemonResponse {
        if let Err(err) = self.keymaps.delete_profile(package_name) {
            return DaemonResponse::Error {
                code: "keymap_delete_failed".into(),
                message: err.to_string(),
            };
        }
        self.handle_list_keymap_profiles()
    }

    pub(crate) fn handle_list_gamepads(&self) -> DaemonResponse {
        let _ = self.started_at;
        let items = enumerate_linux_gamepads()
            .into_iter()
            .map(|dev| GamepadInfo {
                id: dev.id,
                name: dev.name,
                device_path: dev.device_path,
                layout: dev.layout.label().to_string(),
                vendor_id: dev.vendor_id,
                product_id: dev.product_id,
            })
            .collect();
        DaemonResponse::Gamepads { items }
    }

    pub(crate) async fn handle_inject_touch_events(
        &self,
        instance_id: &str,
        events: Vec<GuestTouchPoint>,
    ) -> DaemonResponse {
        let resp = self
            .handle_simple_guest_rpc(
                instance_id,
                GuestRequest::InjectTouchEvents {
                    events: events.clone(),
                },
            )
            .await;
        if resp == DaemonResponse::Ok
            && let Ok(uuid) = Uuid::parse_str(instance_id)
        {
            self.mirror_touch_to_followers(uuid, &events).await;
        }
        resp
    }

    pub(crate) async fn handle_notify_foreground_package(
        &self,
        instance_id: &str,
        package_name: String,
    ) -> DaemonResponse {
        let Ok(uuid) = Uuid::parse_str(instance_id) else {
            return invalid_uuid(instance_id);
        };
        self.foreground_packages
            .lock()
            .await
            .insert(uuid, package_name.clone());
        let (width, height) = self
            .repo
            .get_instance(uuid)
            .map_or((1920, 1080), |cfg| (cfg.display.width, cfg.display.height));

        let loaded_profile = {
            let mut engines = self.input_engines.lock().await;
            let engine = engines
                .entry(uuid)
                .or_insert_with(|| KeymapperEngine::new(width, height));
            engine.set_viewport_size(width, height);
            match engine.on_foreground_package_changed(&package_name, &self.keymaps) {
                Ok((_released, profile_name)) => profile_name,
                Err(err) => {
                    return DaemonResponse::Error {
                        code: "keymap_switch_failed".into(),
                        message: err.to_string(),
                    };
                }
            }
        };

        let _ = self.events.send(DaemonEvent::ForegroundPackageChanged {
            instance_id: uuid.to_string(),
            package_name: package_name.clone(),
        });

        DaemonResponse::ActiveKeymapChanged {
            package_name,
            profile_name: loaded_profile,
        }
    }
}

const fn gamepad_mode_code(mode: GamepadMode) -> &'static str {
    match mode {
        GamepadMode::TouchMapped => "touch_mapped",
        GamepadMode::NativePassthrough => "native_passthrough",
    }
}
