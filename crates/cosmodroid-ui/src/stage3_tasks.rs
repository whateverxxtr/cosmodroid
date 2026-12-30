//! Stage 3 UI tasks & COSMIC Notifications Drawer for [`CosmoDroidApp`]:
//! 2-second Instant Resume (`HibernateInstance`), `<100 ms` Eco-Sleep auto-pause/wake,
//! live PipeWire/ADB audio mute, V4L2/USB webcam & microphone controls, and clickable
//! Android -> COSMIC notification inbox.

use cosmic::iced::{Alignment, Length};
use cosmic::prelude::*;
use cosmic::widget;
use cosmodroid_core::ConfigRepository;
use cosmodroid_daemon::DaemonClient;
use cosmodroid_proto::{DaemonRequest, DaemonResponse, HostMediaDevicesInfo};
use uuid::Uuid;

use crate::app::{CosmoDroidApp, Message};
use crate::views::{app_icon_widget, cosmic_card, h_spacer};

impl CosmoDroidApp {
    /// Handles all Stage 3 Instant Resume, Eco-Sleep, live mute, media hardware, and notification messages.
    pub(crate) fn handle_stage3_message(
        &mut self,
        message: Message,
    ) -> Task<cosmic::Action<Message>> {
        match message {
            Message::ToggleMute => {
                self.state.viewport.muted = !self.state.viewport.muted;
                let muted = self.state.viewport.muted;
                self.spawn_set_guest_audio_mute(muted)
            }
            Message::GuestAudioMuteResult(res) => {
                if let Err(err) = res {
                    self.state.last_toast = Some(format!("Ses durumu uygulanamadı: {err}"));
                }
                Task::none()
            }
            Message::HibernateActiveEngine => self.spawn_hibernate_active_engine(),
            Message::HibernateFinished(res) => {
                self.state.hibernating_engine = false;
                self.state.last_toast = Some(match res {
                    Ok(msg) => msg,
                    Err(err) => format!("Uyku modu başarısız: {err}"),
                });
                self.spawn_daemon_poll()
            }
            Message::ClearHibernateState(id) => self.spawn_clear_hibernate_state(id),
            Message::RefreshHostMediaDevices => self.spawn_refresh_host_media_devices(),
            Message::HostMediaDevicesLoaded(res) => {
                match res {
                    Ok(info) => self.state.host_media = info,
                    Err(err) => {
                        self.state.last_toast = Some(format!("Donanım taraması başarısız: {err}"));
                    }
                }
                Task::none()
            }
            Message::ToggleActiveAudio(enabled) => {
                self.spawn_update_active_media_devices(Some(enabled), None, None)
            }
            Message::ToggleActiveMicrophone(enabled) => {
                self.spawn_update_active_media_devices(None, Some(enabled), None)
            }
            Message::SelectActiveWebcam(cam) => {
                self.spawn_update_active_media_devices(None, None, Some(cam))
            }
            Message::MediaDevicesUpdated(res) => {
                let repo = ConfigRepository::new(self.paths.clone());
                self.state.instances = repo.list_instances().unwrap_or_default();
                self.state.last_toast = Some(match res {
                    Ok(msg) => msg,
                    Err(err) => format!("Donanım ayarı kaydedilemedi: {err}"),
                });
                self.spawn_daemon_poll()
            }
            Message::OpenNotificationApp(pkg) => {
                self.set_show_context(false);
                self.spawn_launch_guest_app(pkg)
            }
            Message::ClearNotifications => {
                self.state.notifications.clear();
                Task::none()
            }
            Message::WindowFocusChanged(focused) => self.on_window_focus_changed(focused),
            Message::WindowCloseRequested => self.on_window_close_requested(),
            _ => Task::none(),
        }
    }

    /// Context drawer listing recent Android notifications with extracted app icons and 1-click open.
    pub(crate) fn notifications_drawer(&self) -> Element<'_, Message> {
        let sp = cosmic::theme::spacing();
        let header = widget::row::with_capacity(3)
            .push(widget::text::caption(format!(
                "Aktarım: {}",
                if self.state.global_config.forward_android_notifications {
                    "COSMIC Masaüstü Açık"
                } else {
                    "Kapalı"
                }
            )))
            .push(h_spacer())
            .push(widget::button::text("Temizle").on_press(Message::ClearNotifications))
            .align_y(Alignment::Center);

        let mut col = widget::column::with_capacity(self.state.notifications.len() + 2)
            .push(header)
            .spacing(sp.space_xs);

        if self.state.notifications.is_empty() {
            col = col.push(cosmic_card(
                widget::column::with_capacity(2)
                    .push(widget::text::body("Henüz yeni Android bildirimi yok"))
                    .push(widget::text::caption(
                        "WhatsApp, Discord, Telegram veya oyun bildirimleri geldiğinde hem COSMIC masaüstü bildirimi olarak düşer hem burada listelenir.",
                    ))
                    .spacing(sp.space_xxs),
            ));
            return col.into();
        }

        for item in &self.state.notifications {
            let cached = self
                .state
                .store_icon_paths
                .get(&item.package_name)
                .map(AsRef::as_ref);
            let icon = app_icon_widget(
                &item.app_label,
                &item.package_name,
                self.state.app_icon_png_for(&item.package_name),
                cached,
                32.0,
            );
            let card_row = widget::row::with_capacity(3)
                .push(icon)
                .push(
                    widget::column::with_capacity(3)
                        .push(widget::text::caption(format!(
                            "{} • {}",
                            item.app_label, item.received_at
                        )))
                        .push(widget::text::body(&item.title))
                        .push(widget::text::caption(&item.body))
                        .spacing(2)
                        .width(Length::Fill),
                )
                .push(
                    widget::button::suggested("Aç")
                        .on_press(Message::OpenNotificationApp(item.package_name.clone())),
                )
                .spacing(sp.space_xs)
                .align_y(Alignment::Center);
            col = col.push(cosmic_card(card_row));
        }

        col.into()
    }

    pub(crate) fn spawn_refresh_host_media_devices(&self) -> Task<cosmic::Action<Message>> {
        let socket = self.paths.daemon_socket();
        Task::perform(
            async move {
                if let Ok(mut client) = DaemonClient::connect(&socket, "cosmodroid-ui").await
                    && let Ok(DaemonResponse::HostMediaDevices { info }) =
                        client.call(DaemonRequest::ListHostMediaDevices).await
                {
                    return Ok(info);
                }
                Ok(cosmodroid_daemon::media_hw::probe_host_media_devices(false).await)
            },
            |res| cosmic::action::app(Message::HostMediaDevicesLoaded(res)),
        )
    }

    fn spawn_set_guest_audio_mute(&self, muted: bool) -> Task<cosmic::Action<Message>> {
        let Some(instance_id) = self.resolve_target_instance_id() else {
            return Task::none();
        };
        let socket = self.paths.daemon_socket();
        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&socket, "cosmodroid-ui")
                    .await
                    .map_err(|e| format!("cosmodroid-daemon bağlantısı yok: {e}"))?;
                match client
                    .call(DaemonRequest::SetGuestAudioMute {
                        instance_id: instance_id.to_string(),
                        muted,
                    })
                    .await
                    .map_err(|e| e.to_string())?
                {
                    DaemonResponse::Ok => Ok(()),
                    DaemonResponse::Error { message, .. } => Err(message),
                    other => Err(format!("beklenmeyen daemon yanıtı: {other:?}")),
                }
            },
            |res| cosmic::action::app(Message::GuestAudioMuteResult(res)),
        )
    }

    fn spawn_hibernate_active_engine(&mut self) -> Task<cosmic::Action<Message>> {
        let Some(instance_id) = self.resolve_target_instance_id() else {
            self.state.last_toast = Some("Uyku moduna alınacak aktif motor yok.".into());
            return Task::none();
        };
        let status = self.state.runtime_state_for(instance_id);
        if status == "stopped" {
            self.state.last_toast = Some("Android motoru zaten durmuş durumda.".into());
            return Task::none();
        }
        if status == "paused" {
            self.state.last_toast = Some("Motor zaten Eco-Uyku (0 FPS) modunda.".into());
            return Task::none();
        }

        self.flush_pending_playtime();
        self.state.hibernating_engine = true;
        self.state.last_toast = Some("Anında Açılış uyku durumu kaydediliyor...".into());
        let socket = self.paths.daemon_socket();
        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&socket, "cosmodroid-ui")
                    .await
                    .map_err(|e| format!("cosmodroid-daemon bağlantısı yok: {e}"))?;
                match client
                    .call(DaemonRequest::HibernateInstance {
                        instance_id: instance_id.to_string(),
                    })
                    .await
                    .map_err(|e| e.to_string())?
                {
                    DaemonResponse::HibernateResult { message, .. } => Ok(message),
                    DaemonResponse::Ok => Ok("Motor uyku moduna alındı.".into()),
                    DaemonResponse::Error { message, .. } => Err(message),
                    other => Err(format!("beklenmeyen daemon yanıtı: {other:?}")),
                }
            },
            |res| cosmic::action::app(Message::HibernateFinished(res)),
        )
    }

    fn spawn_clear_hibernate_state(&self, instance_id: Uuid) -> Task<cosmic::Action<Message>> {
        let socket = self.paths.daemon_socket();
        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&socket, "cosmodroid-ui")
                    .await
                    .map_err(|e| format!("cosmodroid-daemon bağlantısı yok: {e}"))?;
                match client
                    .call(DaemonRequest::ClearHibernateState {
                        instance_id: instance_id.to_string(),
                    })
                    .await
                    .map_err(|e| e.to_string())?
                {
                    DaemonResponse::Ok => Ok("Anında Açılış uyku dosyası temizlendi.".into()),
                    DaemonResponse::Error { message, .. } => Err(message),
                    other => Err(format!("beklenmeyen daemon yanıtı: {other:?}")),
                }
            },
            |res| cosmic::action::app(Message::HibernateFinished(res)),
        )
    }

    #[allow(clippy::option_option)]
    fn spawn_update_active_media_devices(
        &mut self,
        audio_patch: Option<bool>,
        mic_patch: Option<bool>,
        webcam_patch: Option<Option<String>>,
    ) -> Task<cosmic::Action<Message>> {
        let Some(instance_id) = self.ensure_default_engine_instance() else {
            self.state.last_toast =
                Some("Donanım ayarı için önce Android sistem imajını indirin.".into());
            return Task::none();
        };
        let Some(inst) = self
            .state
            .instances
            .iter()
            .find(|i| i.id == instance_id)
            .cloned()
        else {
            return Task::none();
        };

        let enable_audio = audio_patch.unwrap_or(inst.enable_audio);
        let enable_microphone = mic_patch.unwrap_or(inst.enable_microphone);
        let webcam_device = webcam_patch.unwrap_or(inst.webcam_device);
        let socket = self.paths.daemon_socket();
        let paths = self.paths.clone();

        Task::perform(
            async move {
                if let Ok(mut client) = DaemonClient::connect(&socket, "cosmodroid-ui").await {
                    return match client
                        .call(DaemonRequest::SetInstanceMediaDevices {
                            instance_id: instance_id.to_string(),
                            enable_audio,
                            enable_microphone,
                            webcam_device: webcam_device.clone(),
                        })
                        .await
                        .map_err(|e| e.to_string())?
                    {
                        DaemonResponse::InstanceUpdated { .. } | DaemonResponse::Ok => {
                            Ok(format_media_update_toast(
                                enable_audio,
                                enable_microphone,
                                webcam_device.as_deref(),
                            ))
                        }
                        DaemonResponse::Error { message, .. } => Err(message),
                        other => Err(format!("beklenmeyen daemon yanıtı: {other:?}")),
                    };
                }

                let repo = ConfigRepository::new(paths);
                let mut cfg = repo.get_instance(instance_id).map_err(|e| e.to_string())?;
                cfg.enable_audio = enable_audio;
                cfg.enable_microphone = enable_microphone;
                cfg.webcam_device.clone_from(&webcam_device);
                repo.save_instance(&cfg).map_err(|e| e.to_string())?;
                Ok(format_media_update_toast(
                    enable_audio,
                    enable_microphone,
                    webcam_device.as_deref(),
                ))
            },
            |res| cosmic::action::app(Message::MediaDevicesUpdated(res)),
        )
    }

    fn on_window_focus_changed(&mut self, focused: bool) -> Task<cosmic::Action<Message>> {
        let Some(id) = self.state.viewport.active_instance_id else {
            return Task::none();
        };
        let rt = self.state.runtime_state_for(id);
        if !focused
            && self.state.global_config.enable_eco_mode_when_unfocused
            && !self.is_on_instances_view()
            && rt == "running"
            && self.state.active_boot_completed()
        {
            return self.spawn_silent_pause_or_resume(id, true);
        }
        if focused && self.is_on_instances_view() && rt == "paused" {
            return self.spawn_silent_pause_or_resume(id, false);
        }
        Task::none()
    }

    fn on_window_close_requested(&mut self) -> Task<cosmic::Action<Message>> {
        self.flush_pending_playtime();
        if !self.state.global_config.background_eco_sleep_on_close {
            return Task::none();
        }
        let Some(id) = self.state.viewport.active_instance_id else {
            return Task::none();
        };
        if self.state.runtime_state_for(id) == "running" {
            return self.spawn_silent_pause_or_resume(id, true);
        }
        Task::none()
    }

    fn spawn_silent_pause_or_resume(
        &self,
        instance_id: Uuid,
        pause: bool,
    ) -> Task<cosmic::Action<Message>> {
        let socket = self.paths.daemon_socket();
        let req = if pause {
            DaemonRequest::PauseInstance {
                instance_id: instance_id.to_string(),
            }
        } else {
            DaemonRequest::ResumeInstance {
                instance_id: instance_id.to_string(),
            }
        };
        Task::perform(
            async move {
                if let Ok(mut client) = DaemonClient::connect(&socket, "cosmodroid-ui").await {
                    let _ = client.call(req).await;
                }
            },
            |()| cosmic::action::app(Message::RefreshDaemon),
        )
    }
}

fn format_media_update_toast(audio: bool, mic: bool, cam: Option<&str>) -> String {
    let aud_str = if audio { "Açık" } else { "Kapalı" };
    let mic_str = if mic { "Açık" } else { "Kapalı" };
    let cam_str = cam.unwrap_or("Kapalı");
    format!("Donanım güncellendi • Ses: {aud_str} • Mikrofon: {mic_str} • Webcam: {cam_str}")
}

/// Default placeholder media hardware summary before first async daemon probe finishes.
#[must_use]
pub(crate) fn initial_host_media_info() -> HostMediaDevicesInfo {
    HostMediaDevicesInfo {
        webcams: Vec::new(),
        audio_backend: "Algılanıyor...".into(),
        microphone_available: false,
        tray_registered: false,
    }
}
