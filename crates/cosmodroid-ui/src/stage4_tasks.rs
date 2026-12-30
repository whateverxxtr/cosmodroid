//! Stage 4 Pro Gaming Pack & 60–120 FPS GPU Pipeline tasks for [`CosmoDroidApp`]:
//! `wgpu` AMD `FidelityFX` CAS sharpening, 60/90/120 FPS pacing, QEMU D-Bus GL preference,
//! `F2` live drag-drop Keymapper HUD, Visual Macro Recorder & Loop Executor, curated 120 FPS
//! game profile auto-switching, and instant `F9` Screenshot / `F10` 30-Second Clip capture.

use std::sync::atomic::Ordering;
use std::time::Duration;

use cosmic::prelude::*;
use cosmodroid_daemon::DaemonClient;
use cosmodroid_input::{
    ControlBinding, MacroStep, NormalizedPoint, built_in_game_preset_for, expand_macro_loop,
    recommended_120fps_hint,
};
use cosmodroid_proto::{DaemonRequest, DaemonResponse};

use crate::app::{CosmoDroidApp, Message};
use crate::media_capture::{save_instant_screenshot, save_replay_clip};
use crate::viewport_hud::ViewportHudConfig;
use crate::viewport_widget::ViewportInputEvent;
use crate::vnc_client::VncInputCommand;

impl CosmoDroidApp {
    /// Handles all Stage 4 GPU/CAS, `F2` HUD, Macro Recorder, Game Preset, and `F9`/`F10` messages.
    pub(crate) fn handle_stage4_message(
        &mut self,
        message: Message,
    ) -> Task<cosmic::Action<Message>> {
        match message {
            Message::ToggleKeymapHudEdit => self.on_toggle_keymap_hud_edit(),
            Message::SetKeymapHudOpacity(pct) => {
                self.state.global_config.keymap_hud_opacity = pct.clamp(15, 100);
                self.persist_global_config();
                Task::none()
            }
            Message::QuickAddHudBinding(kind) => self.on_quick_add_hud_binding(kind),
            Message::ToggleKeymapRuntime(enabled) => {
                self.state.keymapper.runtime_enabled = enabled;
                self.state.keymapper.live_pressed_keys.clear();
                self.state.last_toast = Some(if enabled {
                    "Canlı Keymapper tuş çalıştırma AÇIK.".into()
                } else {
                    "Canlı Keymapper duraklatıldı (normal klavye modu).".into()
                });
                Task::none()
            }
            Message::ToggleMobaRightClickMove(enabled) => {
                self.state.keymapper.active_profile.moba_right_click_move = enabled;
                self.state.last_toast = Some(if enabled {
                    "MOBA sağ-tık hareket modu açıldı.".into()
                } else {
                    "MOBA sağ-tık hareket modu kapatıldı.".into()
                });
                Task::none()
            }
            Message::ApplyGamePreset(pkg) => self.on_apply_game_preset(&pkg),
            Message::ToggleMacroRecording => self.on_toggle_macro_recording(),
            Message::ClearRecordedMacro => {
                self.state.keymapper.macro_recorder.clear();
                self.state.last_toast = Some("Kaydedilen makro adımları temizlendi.".into());
                Task::none()
            }
            Message::AddMacroWaitStep(ms) => {
                self.state.keymapper.macro_recorder.push_wait(ms);
                Task::none()
            }
            Message::MacroHotkeyDraftChanged(k) => {
                self.state.keymapper.macro_hotkey_draft = k;
                Task::none()
            }
            Message::MacroLabelDraftChanged(l) => {
                self.state.keymapper.macro_label_draft = l;
                Task::none()
            }
            Message::SetMacroLoopCount(n) => {
                self.state.keymapper.macro_loop_count = n.clamp(1, 50);
                Task::none()
            }
            Message::SaveRecordedMacro => self.on_save_recorded_macro(),
            Message::PlayRecordedMacro => {
                let steps = self.state.keymapper.macro_recorder.steps().to_vec();
                let label = self.state.keymapper.macro_label_draft.clone();
                self.spawn_play_macro_steps(&steps, label)
            }
            Message::PlayMacroBinding(idx) => self.on_play_macro_binding(idx),
            Message::MacroPlaybackFinished(res) => {
                self.state.keymapper.macro_playing = false;
                self.state.last_toast = Some(match res {
                    Ok(msg) => msg,
                    Err(err) => format!("Makro oynatılamadı: {err}"),
                });
                Task::none()
            }
            Message::CaptureScreenshot => self.spawn_capture_screenshot(),
            Message::SaveReplayClip => self.spawn_save_replay_clip(),
            Message::MediaCaptureFinished(res) => {
                self.state.viewport.saving_clip = false;
                self.state.last_toast = Some(match res {
                    Ok(msg) => msg,
                    Err(err) => format!("Yakalama başarısız: {err}"),
                });
                Task::none()
            }
            other => self.handle_stage4_settings_message(&other),
        }
    }

    fn handle_stage4_settings_message(
        &mut self,
        message: &Message,
    ) -> Task<cosmic::Action<Message>> {
        match *message {
            Message::SetTargetFps(fps) => self.on_set_target_fps(fps),
            Message::SetCasSharpness(val) => self.on_set_cas_sharpness(val),
            Message::SetUseWgpuGpuViewport(enabled) => {
                self.state.global_config.use_wgpu_gpu_viewport = enabled;
                self.persist_global_config();
                self.state.last_toast = Some(if enabled {
                    "wgpu kalıcı GPU doku & CAS shader motoru açıldı.".into()
                } else {
                    "Klasik yazılım/atlas görüntüleme moduna geçildi.".into()
                });
                Task::none()
            }
            Message::SetPreferDbusGpuDisplay(enabled) => {
                self.state.global_config.prefer_dbus_gpu_display = enabled;
                self.persist_global_config();
                self.state.last_toast = Some(if enabled {
                    "QEMU D-Bus GPU (DMA-BUF) ekran köprüsü tercih edilecek (sonraki motor başlatmasında).".into()
                } else {
                    "Yüksek yenilemeli Gömülü GL/RFB ekran köprüsü seçildi.".into()
                });
                Task::none()
            }
            Message::SetShowFpsCrosshair(enabled) => {
                self.state.global_config.show_fps_crosshair = enabled;
                self.persist_global_config();
                Task::none()
            }
            Message::SetEnableReplayBuffer(enabled) => {
                self.state.global_config.enable_replay_buffer = enabled;
                let secs = self.state.global_config.replay_buffer_secs;
                if let Ok(mut buf) = self.state.viewport.replay_buffer.lock() {
                    buf.configure(enabled, secs);
                }
                self.persist_global_config();
                Task::none()
            }
            Message::SetReplayBufferSecs(secs) => {
                let clamped = secs.clamp(10, 60);
                self.state.global_config.replay_buffer_secs = clamped;
                let enabled = self.state.global_config.enable_replay_buffer;
                if let Ok(mut buf) = self.state.viewport.replay_buffer.lock() {
                    buf.configure(enabled, clamped);
                }
                self.persist_global_config();
                Task::none()
            }
            Message::SetAutoApplyGameProfile(enabled) => {
                self.state.global_config.auto_apply_game_profile = enabled;
                self.persist_global_config();
                Task::none()
            }
            _ => Task::none(),
        }
    }

    /// Handles Stage 4 interactive viewport events (`F2` drag-drop, macro capture, live keymap/MOBA).
    pub(crate) fn handle_stage4_viewport_input(
        &mut self,
        evt: ViewportInputEvent,
    ) -> Task<cosmic::Action<Message>> {
        match evt {
            ViewportInputEvent::SelectHudBinding(idx) => {
                self.state.keymapper.hud_selected_binding = Some(idx);
                Task::none()
            }
            ViewportInputEvent::MoveHudBinding { index, position } => {
                if let Some(binding) = self.state.keymapper.active_profile.bindings.get_mut(index) {
                    binding.set_primary_position(position);
                }
                Task::none()
            }
            ViewportInputEvent::MacroTap { position, hold_ms } => {
                self.state
                    .keymapper
                    .macro_recorder
                    .record_tap(position, hold_ms);
                Task::none()
            }
            ViewportInputEvent::MacroSwipe {
                from,
                to,
                duration_ms,
            } => {
                self.state
                    .keymapper
                    .macro_recorder
                    .record_swipe(from, to, duration_ms);
                Task::none()
            }
            ViewportInputEvent::KeymapKey { code, pressed } => {
                self.execute_live_keymap_key(&code, pressed)
            }
            ViewportInputEvent::MobaRightClick { position, pressed } => {
                self.execute_moba_right_click(position, pressed);
                Task::none()
            }
            ViewportInputEvent::Vnc(_)
            | ViewportInputEvent::UnicodeText(_)
            | ViewportInputEvent::PasteFromHost => Task::none(),
        }
    }

    /// Auto-activates a saved `.ron` or curated built-in 120 FPS game profile for `package_name`.
    pub(crate) fn maybe_auto_apply_game_profile(&mut self, package_name: &str) {
        if !self.state.global_config.auto_apply_game_profile {
            return;
        }
        if let Some(saved) = self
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
                .clone_from(&saved.package_name);
            self.state.keymapper.active_profile = saved;
            self.state.keymapper.runtime_enabled = true;
            return;
        }
        if let Some(preset) = built_in_game_preset_for(package_name) {
            let name = preset.profile_name.clone();
            self.state
                .keymapper
                .package_input
                .clone_from(&preset.package_name);
            self.state.keymapper.active_profile = preset;
            self.state.keymapper.runtime_enabled = true;
            self.state.viewport.show_keymap_overlay = true;
            if let Some((_dev, fps)) = recommended_120fps_hint(package_name)
                && fps > self.state.global_config.target_fps
            {
                self.state
                    .viewport
                    .target_fps_atomic
                    .store(fps, Ordering::Relaxed);
            }
            self.state.viewport.status_banner =
                format!("Otomatik Oyun Profili: {name} • F2 ile düzenle");
        }
    }

    fn on_toggle_keymap_hud_edit(&mut self) -> Task<cosmic::Action<Message>> {
        let entering = !self.state.keymapper.hud_edit_mode;
        self.state.keymapper.hud_edit_mode = entering;
        if entering {
            self.state.viewport.show_keymap_overlay = true;
            self.state.last_toast = Some(
                "F2 HUD Düzenleme Modu AÇIK — Tuşları ekran üzerinde sürükle-bırak konumlandırıp 'Kaydet'e bas.".into(),
            );
        } else {
            self.state.keymapper.hud_selected_binding = None;
            self.state.last_toast =
                Some("F2 HUD Düzenleme kapatıldı — oyun kontrolüne dönüldü.".into());
        }
        Task::none()
    }

    fn on_quick_add_hud_binding(&mut self, kind: usize) -> Task<cosmic::Action<Message>> {
        let binding = match kind {
            1 => ControlBinding::DPad {
                up: "KeyW".into(),
                down: "KeyS".into(),
                left: "KeyA".into(),
                right: "KeyD".into(),
                center: NormalizedPoint::new(0.16, 0.74),
                radius: 0.10,
            },
            2 => ControlBinding::FpsAim {
                toggle_lock_key: "F1".into(),
                fire_button: "MouseLeft".into(),
                center: NormalizedPoint::new(0.62, 0.48),
                sensitivity_x: 1.0,
                sensitivity_y: 1.0,
            },
            3 => ControlBinding::MobaSkillShot {
                key: "KeyQ".into(),
                center: NormalizedPoint::new(0.76, 0.78),
                range_radius: 0.09,
                quick_cast: false,
                label: Some("Yetenek".into()),
            },
            _ => ControlBinding::Tap {
                key: "KeyF".into(),
                position: NormalizedPoint::new(0.50, 0.50),
                label: Some("Tuş".into()),
            },
        };
        let new_idx = self.state.keymapper.active_profile.bindings.len();
        self.state.keymapper.active_profile.bindings.push(binding);
        self.state.keymapper.hud_selected_binding = Some(new_idx);
        self.state.viewport.show_keymap_overlay = true;
        Task::none()
    }

    fn on_apply_game_preset(&mut self, package_name: &str) -> Task<cosmic::Action<Message>> {
        let Some(preset) = built_in_game_preset_for(package_name) else {
            self.state.last_toast = Some(format!(
                "'{package_name}' için hazır oyun profili bulunamadı."
            ));
            return Task::none();
        };
        let name = preset.profile_name.clone();
        self.state
            .keymapper
            .package_input
            .clone_from(&preset.package_name);
        self.state.keymapper.active_profile = preset;
        self.state.keymapper.runtime_enabled = true;
        self.state.viewport.show_keymap_overlay = true;

        if let Some((_dev, fps)) = recommended_120fps_hint(package_name) {
            self.state.global_config.target_fps = fps;
            self.state
                .viewport
                .target_fps_atomic
                .store(fps, Ordering::Relaxed);
            self.persist_global_config();
            self.state.last_toast = Some(format!(
                "{name} yüklendi ({fps} FPS hedefi etkin). F2 ile tuşları sürükleyebilirsin."
            ));
        } else {
            self.state.last_toast = Some(format!("{name} yüklendi."));
        }
        Task::none()
    }

    fn on_toggle_macro_recording(&mut self) -> Task<cosmic::Action<Message>> {
        if self.state.keymapper.macro_recorder.is_recording() {
            self.state.keymapper.macro_recorder.stop();
            let count = self.state.keymapper.macro_recorder.steps().len();
            self.state.last_toast = Some(format!(
                "Makro kaydı durduruldu ({count} adım yakalandı). Keymapper çekmecesinden kaydedebilirsin."
            ));
        } else {
            self.state.keymapper.hud_edit_mode = false;
            self.state.keymapper.macro_recorder.start();
            self.state.last_toast = Some(
                "● Makro kaydı başladı! Oyun ekranındaki tıklama ve kaydırmaların kaydediliyor."
                    .into(),
            );
        }
        Task::none()
    }

    fn on_save_recorded_macro(&mut self) -> Task<cosmic::Action<Message>> {
        let key = self.state.keymapper.macro_hotkey_draft.trim().to_string();
        if key.is_empty() {
            self.state.last_toast = Some("Makro için bir kısayol tuşu girin (örn. KeyM).".into());
            return Task::none();
        }
        let label = self.state.keymapper.macro_label_draft.trim().to_string();
        let Some(binding) = self
            .state
            .keymapper
            .macro_recorder
            .build_binding(key.clone(), label)
        else {
            self.state.last_toast = Some("Önce en az bir makro adımı kaydedin.".into());
            return Task::none();
        };
        self.state.keymapper.macro_recorder.stop();
        self.state.keymapper.active_profile.bindings.push(binding);
        self.state.last_toast = Some(format!(
            "Makro [{key}] profile eklendi — diske yazmak için 'Profili Kaydet (.ron)'a bas."
        ));
        Task::none()
    }

    fn on_play_macro_binding(&mut self, idx: usize) -> Task<cosmic::Action<Message>> {
        let Some(ControlBinding::Macro { steps, label, .. }) = self
            .state
            .keymapper
            .active_profile
            .bindings
            .get(idx)
            .cloned()
        else {
            return Task::none();
        };
        self.spawn_play_macro_steps(&steps, label.unwrap_or_else(|| "Makro".into()))
    }

    fn spawn_play_macro_steps(
        &mut self,
        steps: &[MacroStep],
        label: String,
    ) -> Task<cosmic::Action<Message>> {
        if steps.is_empty() {
            self.state.last_toast = Some("Oynatılacak makro adımı yok.".into());
            return Task::none();
        }
        let Some((gw, gh)) = self.state.viewport.vnc_resolution else {
            self.state.last_toast =
                Some("Makro oynatmak için canlı Android ekranı açık olmalı.".into());
            return Task::none();
        };
        let loops = self.state.keymapper.macro_loop_count.clamp(1, 50);
        let expanded = expand_macro_loop(steps, loops, 350);
        let vnc_tx = self.state.viewport.vnc_input_tx.clone();
        let socket = self.paths.daemon_socket();
        let instance_id = self.resolve_target_instance_id();

        self.state.keymapper.macro_playing = true;
        self.state.last_toast = Some(format!("Makro oynatılıyor: {label} ({loops}× döngü)..."));

        Task::perform(
            async move {
                let mut executed = 0usize;
                for step in expanded {
                    match step {
                        MacroStep::Wait { duration_ms } => {
                            tokio::time::sleep(Duration::from_millis(u64::from(duration_ms))).await;
                        }
                        MacroStep::Tap { position, hold_ms } => {
                            let (px, py) = position.to_pixels(gw, gh);
                            if let Some(tx) = &vnc_tx {
                                let x = u16::try_from(px).unwrap_or(u16::MAX);
                                let y = u16::try_from(py).unwrap_or(u16::MAX);
                                let _ = tx.send(VncInputCommand::Pointer {
                                    x,
                                    y,
                                    button_mask: 1,
                                });
                                tokio::time::sleep(Duration::from_millis(u64::from(
                                    hold_ms.clamp(25, 1_500),
                                )))
                                .await;
                                let _ = tx.send(VncInputCommand::Pointer {
                                    x,
                                    y,
                                    button_mask: 0,
                                });
                            } else if let Some(id) = instance_id
                                && let Ok(mut client) =
                                    DaemonClient::connect(&socket, "cosmodroid-ui").await
                            {
                                let _ = client
                                    .call(DaemonRequest::InjectGuestGesture {
                                        instance_id: id.to_string(),
                                        x1: px,
                                        y1: py,
                                        x2: None,
                                        y2: None,
                                        duration_ms: hold_ms,
                                    })
                                    .await;
                            }
                            executed += 1;
                        }
                        MacroStep::Swipe {
                            from,
                            to,
                            duration_ms,
                        } => {
                            let (x1, y1) = from.to_pixels(gw, gh);
                            let (x2, y2) = to.to_pixels(gw, gh);
                            if let Some(id) = instance_id
                                && let Ok(mut client) =
                                    DaemonClient::connect(&socket, "cosmodroid-ui").await
                            {
                                let _ = client
                                    .call(DaemonRequest::InjectGuestGesture {
                                        instance_id: id.to_string(),
                                        x1,
                                        y1,
                                        x2: Some(x2),
                                        y2: Some(y2),
                                        duration_ms,
                                    })
                                    .await;
                            } else if let Some(tx) = &vnc_tx {
                                send_vnc_interpolated_swipe(tx, x1, y1, x2, y2, duration_ms).await;
                            }
                            executed += 1;
                        }
                    }
                }
                Ok(format!("Makro tamamlandı: {label} ({executed} eylem)."))
            },
            |res| cosmic::action::app(Message::MacroPlaybackFinished(res)),
        )
    }

    fn execute_live_keymap_key(
        &mut self,
        code: &str,
        pressed: bool,
    ) -> Task<cosmic::Action<Message>> {
        if pressed {
            self.state
                .keymapper
                .live_pressed_keys
                .insert(code.to_string());
        } else {
            self.state.keymapper.live_pressed_keys.remove(code);
        }

        let Some((gw, gh)) = self.state.viewport.vnc_resolution else {
            return Task::none();
        };
        let bindings = self.state.keymapper.active_profile.bindings.clone();

        for (idx, binding) in bindings.iter().enumerate() {
            match binding {
                ControlBinding::DPad {
                    up,
                    down,
                    left,
                    right,
                    center,
                    radius,
                } if up.eq_ignore_ascii_case(code)
                    || down.eq_ignore_ascii_case(code)
                    || left.eq_ignore_ascii_case(code)
                    || right.eq_ignore_ascii_case(code) =>
                {
                    let mut dx = 0.0f32;
                    let mut dy = 0.0f32;
                    let held = &self.state.keymapper.live_pressed_keys;
                    if held.iter().any(|k| k.eq_ignore_ascii_case(up)) {
                        dy -= 1.0;
                    }
                    if held.iter().any(|k| k.eq_ignore_ascii_case(down)) {
                        dy += 1.0;
                    }
                    if held.iter().any(|k| k.eq_ignore_ascii_case(left)) {
                        dx -= 1.0;
                    }
                    if held.iter().any(|k| k.eq_ignore_ascii_case(right)) {
                        dx += 1.0;
                    }
                    let len = dx.hypot(dy);
                    if len > 0.01 {
                        let target = NormalizedPoint::new(
                            center.x + (dx / len) * radius,
                            center.y + (dy / len) * radius,
                        );
                        self.send_vnc_touch(target, gw, gh, true);
                    } else {
                        self.send_vnc_touch(*center, gw, gh, false);
                    }
                }
                ControlBinding::Tap { key, position, .. }
                | ControlBinding::RepeatTap { key, position, .. }
                    if key.eq_ignore_ascii_case(code) =>
                {
                    self.send_vnc_touch(*position, gw, gh, pressed);
                }
                ControlBinding::MobaSkillShot { key, center, .. }
                    if key.eq_ignore_ascii_case(code) =>
                {
                    self.send_vnc_touch(*center, gw, gh, pressed);
                }
                ControlBinding::Swipe {
                    key,
                    from,
                    to,
                    duration_ms,
                } if pressed && key.eq_ignore_ascii_case(code) => {
                    return self.spawn_play_macro_steps(
                        &[MacroStep::Swipe {
                            from: *from,
                            to: *to,
                            duration_ms: *duration_ms,
                        }],
                        format!("Swipe [{key}]"),
                    );
                }
                ControlBinding::Macro { key, .. } if pressed && key.eq_ignore_ascii_case(code) => {
                    return self.on_play_macro_binding(idx);
                }
                _ => {}
            }
        }
        Task::none()
    }

    fn execute_moba_right_click(&self, cursor_norm: NormalizedPoint, pressed: bool) {
        let Some((gw, gh)) = self.state.viewport.vnc_resolution else {
            return;
        };
        let (center, radius) = self
            .state
            .keymapper
            .active_profile
            .bindings
            .iter()
            .find_map(|b| match b {
                ControlBinding::DPad { center, radius, .. } => Some((*center, *radius)),
                _ => None,
            })
            .unwrap_or((NormalizedPoint::new(0.15, 0.76), 0.10));

        if !pressed {
            self.send_vnc_touch(center, gw, gh, false);
            return;
        }
        let dx = cursor_norm.x - 0.5;
        let dy = cursor_norm.y - 0.5;
        let len = dx.hypot(dy).max(0.001);
        let target = NormalizedPoint::new(
            center.x + (dx / len) * radius,
            center.y + (dy / len) * radius,
        );
        self.send_vnc_touch(target, gw, gh, true);
    }

    fn send_vnc_touch(&self, pos: NormalizedPoint, gw: u32, gh: u32, down: bool) {
        let Some(tx) = &self.state.viewport.vnc_input_tx else {
            return;
        };
        let (px, py) = pos.to_pixels(gw, gh);
        let x = u16::try_from(px).unwrap_or(u16::MAX);
        let y = u16::try_from(py).unwrap_or(u16::MAX);
        let _ = tx.send(VncInputCommand::Pointer {
            x,
            y,
            button_mask: u8::from(down),
        });
    }

    fn spawn_capture_screenshot(&mut self) -> Task<cosmic::Action<Message>> {
        let buffer = std::sync::Arc::clone(&self.state.viewport.replay_buffer);
        let app_label = self
            .state
            .viewport
            .active_app_label
            .clone()
            .unwrap_or_else(|| "android".into());
        let socket = self.paths.daemon_socket();
        let instance_id = self.resolve_target_instance_id();

        Task::perform(
            async move {
                match save_instant_screenshot(buffer, &app_label).await {
                    Ok(path) => Ok(format!(
                        "Ekran görüntüsü kaydedildi (F9): {}",
                        path.display()
                    )),
                    Err(mem_err) => {
                        if let Some(id) = instance_id
                            && let Ok(mut client) =
                                DaemonClient::connect(&socket, "cosmodroid-ui").await
                        {
                            let out = crate::media_capture::default_media_output_dir()
                                .join("Screenshots")
                                .join(format!(
                                    "cosmodroid_{}.png",
                                    chrono::Local::now().format("%Y%m%d_%H%M%S")
                                ));
                            if let Ok(DaemonResponse::MediaCaptured { path, .. }) = client
                                .call(DaemonRequest::CaptureScreenshot {
                                    instance_id: id.to_string(),
                                    output_path: out.display().to_string(),
                                })
                                .await
                            {
                                return Ok(format!("Ekran görüntüsü kaydedildi (ADB F9): {path}"));
                            }
                        }
                        Err(mem_err)
                    }
                }
            },
            |res| cosmic::action::app(Message::MediaCaptureFinished(res)),
        )
    }

    fn spawn_save_replay_clip(&mut self) -> Task<cosmic::Action<Message>> {
        if self.state.viewport.saving_clip {
            return Task::none();
        }
        if !self.state.global_config.enable_replay_buffer {
            self.state.last_toast =
                Some("Klip tamponu kapalı — Ayarlar'dan 30 sn Klip Kaydı'nı açın.".into());
            return Task::none();
        }
        self.state.viewport.saving_clip = true;
        let secs = self.state.global_config.replay_buffer_secs;
        self.state.last_toast = Some(format!("Son {secs} saniye klibi hazırlanıyor (F10)..."));
        let buffer = std::sync::Arc::clone(&self.state.viewport.replay_buffer);
        let app_label = self
            .state
            .viewport
            .active_app_label
            .clone()
            .unwrap_or_else(|| "android".into());

        Task::perform(
            async move { save_replay_clip(buffer, &app_label, secs).await },
            |res| cosmic::action::app(Message::MediaCaptureFinished(res)),
        )
    }

    fn on_set_target_fps(&mut self, fps: u32) -> Task<cosmic::Action<Message>> {
        let clamped = fps.clamp(30, 144);
        self.state.global_config.target_fps = clamped;
        self.state
            .viewport
            .target_fps_atomic
            .store(clamped, Ordering::Relaxed);
        self.persist_global_config();
        self.state.last_toast = Some(format!(
            "Hedef yenileme hızı {clamped} FPS olarak anlık güncellendi."
        ));
        Task::none()
    }

    fn on_set_cas_sharpness(&mut self, val: u8) -> Task<cosmic::Action<Message>> {
        let clamped = val.min(100);
        self.state.global_config.cas_sharpness = clamped;
        self.persist_global_config();
        self.state.last_toast = Some(if clamped == 0 {
            "AMD FidelityFX CAS GPU keskinleştirme kapatıldı.".into()
        } else {
            format!("AMD FidelityFX CAS GPU keskinleştirme %{clamped} olarak uygulandı.")
        });
        Task::none()
    }
}

async fn send_vnc_interpolated_swipe(
    tx: &tokio::sync::mpsc::UnboundedSender<VncInputCommand>,
    x1: u32,
    y1: u32,
    x2: u32,
    y2: u32,
    duration_ms: u32,
) {
    const STEPS: u32 = 8;
    let step_delay = Duration::from_millis(u64::from((duration_ms / STEPS).max(10)));
    for i in 0..=STEPS {
        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss
        )]
        let t = (i as f32) / (STEPS as f32);
        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss
        )]
        let cx = ((x1 as f32) + ((x2 as f32) - (x1 as f32)) * t)
            .round()
            .max(0.0) as u16;
        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss
        )]
        let cy = ((y1 as f32) + ((y2 as f32) - (y1 as f32)) * t)
            .round()
            .max(0.0) as u16;
        let _ = tx.send(VncInputCommand::Pointer {
            x: cx,
            y: cy,
            button_mask: 1,
        });
        if i < STEPS {
            tokio::time::sleep(step_delay).await;
        }
    }
    let _ = tx.send(VncInputCommand::Pointer {
        x: u16::try_from(x2).unwrap_or(u16::MAX),
        y: u16::try_from(y2).unwrap_or(u16::MAX),
        button_mask: 0,
    });
}

impl crate::state::UiState {
    /// Builds the live [`ViewportHudConfig`] reflecting HUD edit mode, opacity, crosshair,
    /// active profile, and FPS / CAS / Replay telemetry pill.
    #[must_use]
    pub fn build_viewport_hud_config(&self) -> ViewportHudConfig {
        let has_fps_aim = self
            .keymapper
            .active_profile
            .bindings
            .iter()
            .any(|b| matches!(b, ControlBinding::FpsAim { .. }));
        let show_crosshair = self.global_config.show_fps_crosshair
            && (self.keymapper.fps_pointer_locked
                || (self.viewport.show_keymap_overlay && has_fps_aim));

        let telemetry_pill = if self.viewport.show_fps_hud || self.viewport.saving_clip {
            let cas = self.global_config.cas_sharpness;
            let cas_tag = if cas > 0 {
                format!(" • CAS %{cas}")
            } else {
                String::new()
            };
            let clip_tag = if self.viewport.saving_clip {
                " • KLİP KAYDEDİLİYOR...".to_string()
            } else if self.global_config.enable_replay_buffer {
                let secs = self
                    .viewport
                    .replay_buffer
                    .lock()
                    .map_or(0, |b| b.buffered_secs());
                format!(" • F10: {secs}sn")
            } else {
                String::new()
            };
            Some(format!(
                "{:.0} FPS ({:.1} ms) • {}{cas_tag}{clip_tag}",
                self.viewport.fps,
                self.viewport.frame_time_ms,
                self.viewport.transport.label()
            ))
        } else {
            None
        };

        ViewportHudConfig {
            bindings: self.keymapper.active_profile.bindings.clone(),
            show_overlay: self.viewport.show_keymap_overlay,
            edit_mode: self.keymapper.hud_edit_mode,
            opacity: f32::from(self.global_config.keymap_hud_opacity.clamp(15, 100)) / 100.0,
            show_crosshair,
            fps_locked: self.keymapper.fps_pointer_locked,
            moba_right_click_move: self.keymapper.active_profile.moba_right_click_move,
            macro_recording: self.keymapper.macro_recorder.is_recording(),
            keymap_runtime_active: self.keymapper.runtime_enabled,
            selected_binding: self.keymapper.hud_selected_binding,
            telemetry_pill,
        }
    }
}
