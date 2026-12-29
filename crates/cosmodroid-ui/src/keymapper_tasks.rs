//! Keymapper editor state updates and async `.ron` persistence tasks for [`CosmoDroidApp`].

use cosmic::prelude::*;
use cosmodroid_daemon::DaemonClient;
use cosmodroid_input::{
    ControlBinding, GamepadMode, KeymapPresetKind, KeymapProfile, KeymapRepository,
    NormalizedPoint, enumerate_linux_gamepads,
};
use cosmodroid_proto::{DaemonRequest, DaemonResponse};

use crate::app::{CosmoDroidApp, Message};

impl CosmoDroidApp {
    pub(crate) fn on_apply_keymap_preset(&mut self, kind: KeymapPresetKind) {
        let pkg = self.resolved_keymap_package();
        self.state.keymapper.active_profile = KeymapProfile::from_preset(pkg.clone(), kind);
        self.state.keymapper.package_input = pkg;
        self.state.last_toast = Some(format!(
            "Şablon uygulandı: {}",
            self.state.keymapper.active_profile.profile_name
        ));
    }

    pub(crate) fn on_select_saved_keymap(&mut self, package_name: &str) {
        if let Some(found) = self
            .state
            .keymapper
            .saved_profiles
            .iter()
            .find(|p| p.package_name == package_name)
            .cloned()
        {
            self.state
                .keymapper
                .package_input
                .clone_from(&found.package_name);
            self.state.keymapper.active_profile = found;
            self.state.last_toast = Some(format!("'{package_name}' keymap profili yüklendi."));
        }
    }

    pub(crate) fn on_add_keymap_binding(&mut self) {
        let km = &mut self.state.keymapper;
        let key = if km.new_key_input.trim().is_empty() {
            "KeyE".to_string()
        } else {
            km.new_key_input.trim().to_string()
        };
        let label = {
            let trimmed = km.new_label_input.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        };
        let x = km
            .new_x_input
            .trim()
            .parse::<f32>()
            .unwrap_or(0.5)
            .clamp(0.0, 1.0);
        let y = km
            .new_y_input
            .trim()
            .parse::<f32>()
            .unwrap_or(0.5)
            .clamp(0.0, 1.0);
        let pos = NormalizedPoint::new(x, y);

        let binding = match km.new_binding_kind {
            1 => ControlBinding::DPad {
                up: "KeyW".into(),
                down: "KeyS".into(),
                left: "KeyA".into(),
                right: "KeyD".into(),
                center: pos,
                radius: 0.10,
            },
            2 => ControlBinding::FpsAim {
                toggle_lock_key: "F1".into(),
                fire_button: "MouseLeft".into(),
                center: pos,
                sensitivity_x: 1.0,
                sensitivity_y: 1.0,
            },
            3 => ControlBinding::MobaSkillShot {
                key,
                center: pos,
                range_radius: 0.08,
                quick_cast: false,
                label,
            },
            4 => ControlBinding::Swipe {
                key,
                from: pos,
                to: NormalizedPoint::new((pos.x + 0.10).min(0.98), (pos.y - 0.08).max(0.02)),
                duration_ms: 100,
            },
            _ => ControlBinding::Tap {
                key,
                position: pos,
                label,
            },
        };

        let summary = binding.summary();
        km.active_profile.bindings.push(binding);
        self.state.last_toast = Some(format!("Kontrol eklendi: {summary}"));
    }

    pub(crate) fn on_remove_keymap_binding(&mut self, index: usize) {
        let bindings = &mut self.state.keymapper.active_profile.bindings;
        if index < bindings.len() {
            bindings.remove(index);
            self.state.last_toast = Some("Tuş ataması kaldırıldı.".into());
        }
    }

    pub(crate) fn on_adjust_fps_sensitivity(&mut self, delta: f32) {
        for binding in &mut self.state.keymapper.active_profile.bindings {
            if let ControlBinding::FpsAim {
                sensitivity_x,
                sensitivity_y,
                ..
            } = binding
            {
                *sensitivity_x = (*sensitivity_x + delta).clamp(0.2, 5.0);
                *sensitivity_y = (*sensitivity_y + delta).clamp(0.2, 5.0);
            }
        }
    }

    pub(crate) fn on_set_gamepad_mode(&mut self, mode: GamepadMode) {
        self.state.keymapper.active_profile.gamepad_mode = mode;
        self.state.last_toast = Some(match mode {
            GamepadMode::TouchMapped => {
                "Gamepad modu: Dokunmatik Eşleme (Touch-Only oyunlar)".into()
            }
            GamepadMode::NativePassthrough => "Gamepad modu: Doğal Passthrough (VirtIO)".into(),
        });
    }

    pub(crate) fn on_toggle_fps_pointer_lock(&mut self) {
        self.state.keymapper.fps_pointer_locked = !self.state.keymapper.fps_pointer_locked;
        self.state.viewport.status_banner = if self.state.keymapper.fps_pointer_locked {
            "FPS Fare Kilidi etkin (çıkmak için F1 veya Esc).".into()
        } else {
            "FPS Fare Kilidi serbest bırakıldı.".into()
        };
    }

    pub(crate) fn on_refresh_gamepads(&mut self) {
        self.state.keymapper.gamepads = enumerate_linux_gamepads();
        let count = self.state.keymapper.gamepads.len();
        self.state.last_toast = Some(format!("{count} Linux gamepad algılandı."));
    }

    pub(crate) fn spawn_save_keymap_profile(&mut self) -> Task<cosmic::Action<Message>> {
        let pkg = self.resolved_keymap_package();
        self.state
            .keymapper
            .active_profile
            .package_name
            .clone_from(&pkg);
        let profile = self.state.keymapper.active_profile.clone();
        let socket = self.paths.daemon_socket();
        let paths = self.paths.clone();

        Task::perform(
            async move {
                let ron_str = profile.to_ron_pretty().map_err(|e| e.to_string())?;
                if let Ok(mut client) = DaemonClient::connect(&socket, "cosmodroid-ui").await {
                    return match client
                        .call(DaemonRequest::SaveKeymapProfile {
                            profile_ron: ron_str,
                        })
                        .await
                        .map_err(|e| e.to_string())?
                    {
                        DaemonResponse::KeymapProfiles { .. } => {
                            Ok(format!("'{pkg}' keymap profili (.ron) kaydedildi."))
                        }
                        DaemonResponse::Error { message, .. } => Err(message),
                        other => Err(format!("beklenmeyen yanıt: {other:?}")),
                    };
                }
                let repo = KeymapRepository::new(paths);
                repo.save_profile(&profile).map_err(|e| e.to_string())?;
                Ok(format!("'{pkg}' keymap profili (.ron) kaydedildi."))
            },
            |res| cosmic::action::app(Message::KeymapSaved(res)),
        )
    }

    pub(crate) fn spawn_delete_keymap_profile(
        &self,
        package_name: String,
    ) -> Task<cosmic::Action<Message>> {
        let socket = self.paths.daemon_socket();
        let paths = self.paths.clone();

        Task::perform(
            async move {
                if let Ok(mut client) = DaemonClient::connect(&socket, "cosmodroid-ui").await {
                    return match client
                        .call(DaemonRequest::DeleteKeymapProfile {
                            package_name: package_name.clone(),
                        })
                        .await
                        .map_err(|e| e.to_string())?
                    {
                        DaemonResponse::KeymapProfiles { .. } => {
                            Ok(format!("'{package_name}' keymap profili silindi."))
                        }
                        DaemonResponse::Error { message, .. } => Err(message),
                        other => Err(format!("beklenmeyen yanıt: {other:?}")),
                    };
                }
                let repo = KeymapRepository::new(paths);
                repo.delete_profile(&package_name)
                    .map_err(|e| e.to_string())?;
                Ok(format!("'{package_name}' keymap profili silindi."))
            },
            |res| cosmic::action::app(Message::KeymapSaved(res)),
        )
    }

    pub(crate) fn on_keymap_saved(&mut self, res: Result<String, String>) {
        let repo = KeymapRepository::new(self.paths.clone());
        self.state.keymapper.saved_profiles = repo.list_profiles().unwrap_or_default();
        self.state.last_toast = Some(match res {
            Ok(msg) => msg,
            Err(err) => format!("Keymap işlemi başarısız: {err}"),
        });
    }

    fn resolved_keymap_package(&self) -> String {
        let trimmed = self.state.keymapper.package_input.trim();
        if trimmed.is_empty() {
            "com.cosmodroid.default".into()
        } else {
            trimmed.to_string()
        }
    }
}
