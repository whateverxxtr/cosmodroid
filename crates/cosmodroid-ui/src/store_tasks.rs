//! Async store tasks, live daemon event subscription, and the `ContextPage::AppDetails`
//! drawer for [`CosmoDroidApp`].

use std::path::{Path, PathBuf};
use std::time::Duration;

use cosmic::iced::{Alignment, Length, Subscription};
use cosmic::prelude::*;
use cosmic::widget;
use cosmodroid_daemon::DaemonClient;
use cosmodroid_proto::{DaemonRequest, DaemonResponse, StoreDetailsInfo, StoreSearchSummary};
use cosmodroid_store::{
    CompatibilityDatabase, StoreAggregator, StoreSource, compatibility_badge_code,
};
use futures_util::SinkExt;

use crate::app::{CosmoDroidApp, Message};
use crate::state::{ContextPage, PlayAuthUiState};

impl CosmoDroidApp {
    /// Background `Subscription` maintaining a persistent `SubscribeEvents` stream against
    /// `cosmodroid-daemon` (reconnecting automatically if the daemon starts/restarts).
    pub(crate) fn daemon_events_subscription(&self) -> Subscription<Message> {
        let socket = self.paths.daemon_socket();
        Subscription::run_with(socket, daemon_event_stream)
    }

    /// Background `Subscription` streaming live RGBA8888 frames at `60–120 FPS` over either
    /// QEMU `org.qemu.Display1` D-Bus GL or pipelined Unix RFB, feeding the `F9`/`F10` replay buffer.
    pub(crate) fn vnc_display_subscription(&self) -> Subscription<Message> {
        if self.state.viewport.dbus_socket_path.is_none()
            && self.state.viewport.vnc_socket_path.is_none()
        {
            return Subscription::none();
        }
        let key = DisplayStreamKey {
            dbus_socket: self.state.viewport.dbus_socket_path.clone(),
            vnc_socket: self.state.viewport.vnc_socket_path.clone(),
            target_fps: std::sync::Arc::clone(&self.state.viewport.target_fps_atomic),
            replay_buffer: std::sync::Arc::clone(&self.state.viewport.replay_buffer),
        };
        Subscription::run_with(key, adaptive_event_stream)
    }

    /// Inline Store Account / Login drawer opened from the Store's top-right `Giriş Yap` button.
    pub(crate) fn store_account_drawer(&self) -> Element<'_, Message> {
        let sp = cosmic::theme::spacing();
        let mut col = widget::column::with_capacity(14).spacing(sp.space_s);

        if self.state.play_auth.authenticated {
            let email = self
                .state
                .play_auth
                .email
                .as_deref()
                .unwrap_or("Anonim Google Play");
            let mode = if self.state.play_auth.is_anonymous {
                "Anonim Dispenser Oturumu"
            } else {
                "Kişisel Google Play Hesabı"
            };
            col = col
                .push(widget::text::title4("Bağlı Mağaza Hesabı"))
                .push(widget::text::body(format!("{email} ({mode})")))
                .push(widget::button::destructive("Oturumu Kapat").on_press(Message::LogoutPlay));
        } else {
            col = col
                .push(widget::text::title4("Mağaza Hesabı Bağla"))
                .push(widget::text::caption(
                    "Başka bir pencere açmadan doğrudan CosmoDroid içinden Google Play veya F-Droid uygulamalarını indirip kurun.",
                ));
        }

        // Fast-path: 1-click Aurora Store install from F-Droid (works immediately without OAuth tokens)
        col = col
            .push(widget::divider::horizontal::default())
            .push(widget::text::title4("Hızlı Başlangıç (Hesap Gerektirmez)"))
            .push(widget::text::caption(
                "F-Droid oyunları ve uygulamaları hemen tek tıkla kurulur. Tüm Google Play oyunlarına Android içinden tek tıkla erişmek için Aurora Store'u da kurabilirsiniz:",
            ))
            .push(
                widget::button::suggested("Aurora Store'u Tek Tıkla Kur (F-Droid)").on_press(
                    Message::RequestInstallApp {
                        package_name: "com.aurora.store".into(),
                        source: "f_droid".into(),
                    },
                ),
            );

        // Anonymous Aurora Dispenser login
        col = col
            .push(widget::divider::horizontal::default())
            .push(widget::text::title4("Anonim Google Play (Aurora Dispenser)"))
            .push(widget::text::caption(
                "Özel veya yerel bir Aurora token dispenser URL'si girerek anonim Play Store indirmelerini açın:",
            ))
            .push(
                widget::text_input(
                    "https://auroraoss.com/api/auth",
                    &self.state.dispenser_url_draft,
                )
                .on_input(Message::DispenserUrlChanged),
            )
            .push(
                widget::button::standard("Anonim Oturum Aç")
                    .on_press(Message::AuthenticatePlayAnonymous),
            );

        // Personal Google Play OAuth / AAS token login
        col = col
            .push(widget::divider::horizontal::default())
            .push(widget::text::title4(
                "Kişisel Google Play Hesabı (AAS / GSF)",
            ))
            .push(
                widget::text_input("E-posta (ör. ad@gmail.com)", &self.state.play_email_draft)
                    .on_input(Message::PlayEmailDraftChanged),
            )
            .push(
                widget::text_input("Auth / AAS Token", &self.state.play_token_draft)
                    .on_input(Message::PlayTokenDraftChanged),
            )
            .push(
                widget::text_input("GSF ID (hex)", &self.state.play_gsf_id_draft)
                    .on_input(Message::PlayGsfIdDraftChanged),
            )
            .push(
                widget::button::suggested("Kişisel Hesabı Bağla")
                    .on_press(Message::SubmitPersonalPlaySession),
            );

        col.into()
    }

    pub(crate) fn app_details_drawer(&self) -> Element<'_, Message> {
        let sp = cosmic::theme::spacing();
        if self.state.loading_app_details {
            return widget::text::body("Uygulama detayları yükleniyor...").into();
        }
        let Some(details) = &self.state.selected_app_details else {
            return widget::text::body("Detaylarını görmek için mağazadan bir uygulama seçin.")
                .into();
        };

        let mut col = widget::column::with_capacity(14).spacing(sp.space_s);
        if let Some(icon_str) = &details.cached_icon_path {
            let p = Path::new(icon_str);
            if p.is_file() {
                col = col.push(
                    widget::image(widget::image::Handle::from_path(p))
                        .width(Length::Fixed(64.0))
                        .height(Length::Fixed(64.0)),
                );
            }
        }

        let size_text = details
            .download_size_bytes
            .map_or_else(|| "Bilinmiyor".into(), format_bytes);
        let abis = if details.available_abis.is_empty() {
            "x86_64, arm64-v8a".into()
        } else {
            details.available_abis.join(", ")
        };

        col = col
            .push(widget::text::title3(&details.title))
            .push(widget::text::caption(format!(
                "{} • {}",
                details.developer, details.package_name
            )))
            .push(widget::text::body(format!(
                "Sürüm: {} (kod {}) • Boyut: {size_text}",
                if details.version_name.is_empty() {
                    "-"
                } else {
                    &details.version_name
                },
                details.version_code
            )))
            .push(widget::text::caption(format!(
                "Kaynak: {} • ABI: {abis} • Uyumluluk: {}",
                details.source, details.compatibility
            )));

        if let Some(note) = &details.compatibility_note {
            col = col.push(widget::text::body(format!("Uyumluluk Notu: {note}")));
        }
        if let Some(gpu) = &details.recommended_gpu {
            col = col.push(widget::text::caption(format!(
                "Önerilen GPU Arka Ucu: {gpu}"
            )));
        }
        if !details.description.is_empty() {
            let excerpt: String = details.description.chars().take(500).collect();
            col = col.push(widget::text::body(excerpt));
        }

        col = col.push(self.target_instance_selector());

        let is_installed = self.state.is_guest_app_installed(&details.package_name);
        let mut action_row = widget::row::with_capacity(3)
            .spacing(sp.space_s)
            .align_y(Alignment::Center);
        if is_installed {
            action_row = action_row.push(
                widget::button::suggested("Uygulamayı Aç")
                    .on_press(Message::LaunchGuestApp(details.package_name.clone())),
            );
        } else {
            action_row = action_row.push(widget::button::suggested("Tek Tıkla Kur").on_press(
                Message::RequestInstallApp {
                    package_name: details.package_name.clone(),
                    source: details.source.clone(),
                },
            ));
        }
        action_row = action_row.push(
            widget::button::destructive("Kaldır")
                .on_press(Message::RequestUninstallApp(details.package_name.clone())),
        );

        col = col.push(action_row);
        col.into()
    }

    fn target_instance_selector(&self) -> Element<'_, Message> {
        let sp = cosmic::theme::spacing();
        let mut col = widget::column::with_capacity(self.state.instances.len() + 1)
            .push(widget::text::caption("Hedef Android Örneği"))
            .spacing(sp.space_xxs);

        if self.state.instances.is_empty() {
            return col
                .push(widget::text::caption(
                    "Henüz örnek yok — üst menüden yeni bir örnek oluşturun.",
                ))
                .into();
        }

        for inst in &self.state.instances {
            let selected = self.state.viewport.active_instance_id == Some(inst.id);
            let label = format!("{} (CID {})", inst.name, inst.vsock_cid);
            let btn = if selected {
                widget::button::suggested(label)
            } else {
                widget::button::standard(label)
            }
            .on_press(Message::SelectTargetInstance(inst.id));
            col = col.push(btn);
        }
        col.into()
    }

    pub(crate) fn spawn_store_search(&mut self) -> Task<cosmic::Action<Message>> {
        let query = self.state.store_query.trim().to_string();
        if query.is_empty() {
            self.state.store_live_results = None;
            return Task::none();
        }
        self.state.store_searching = true;
        let socket = self.paths.daemon_socket();
        let cache_dir = self.paths.store_cache_dir();
        let config_dir = self.paths.config_dir.clone();

        Task::perform(
            async move {
                if let Ok(mut client) = DaemonClient::connect(&socket, "cosmodroid-ui").await {
                    match client
                        .call(DaemonRequest::SearchStore {
                            query: query.clone(),
                            limit: 20,
                        })
                        .await
                        .map_err(|e| e.to_string())?
                    {
                        DaemonResponse::StoreResults { items } => return Ok(items),
                        DaemonResponse::Error { message, .. } => return Err(message),
                        other => return Err(format!("beklenmeyen daemon yanıtı: {other:?}")),
                    }
                }

                let compat = CompatibilityDatabase::load_from_config_dir(&config_dir);
                let agg = StoreAggregator::with_default_providers(Some(cache_dir))
                    .map_err(|e| e.to_string())?
                    .with_compatibility_db(compat);
                let found = agg.search(&query, 20).await.map_err(|e| e.to_string())?;
                Ok(found
                    .into_iter()
                    .map(|d| StoreSearchSummary {
                        package_name: d.package_name,
                        title: d.title,
                        developer: d.developer,
                        summary: d.summary,
                        rating: d.rating,
                        icon_url: d.icon_url,
                        cached_icon_path: None,
                        source: d.source.as_code().to_string(),
                        compatibility: compatibility_badge_code(d.compatibility).to_string(),
                    })
                    .collect())
            },
            |res| cosmic::action::app(Message::StoreSearchFinished(res)),
        )
    }

    pub(crate) fn spawn_store_details(
        &mut self,
        package_name: String,
        source: String,
    ) -> Task<cosmic::Action<Message>> {
        self.context_page = ContextPage::AppDetails;
        self.set_show_context(true);
        self.state.loading_app_details = true;
        let socket = self.paths.daemon_socket();
        let cache_dir = self.paths.store_cache_dir();
        let config_dir = self.paths.config_dir.clone();

        Task::perform(
            async move {
                if let Ok(mut client) = DaemonClient::connect(&socket, "cosmodroid-ui").await {
                    match client
                        .call(DaemonRequest::GetStoreDetails {
                            package_name: package_name.clone(),
                            source: source.clone(),
                        })
                        .await
                        .map_err(|e| e.to_string())?
                    {
                        DaemonResponse::StoreDetails { details } => return Ok(*details),
                        DaemonResponse::Error { message, .. } => return Err(message),
                        other => return Err(format!("beklenmeyen yanıt: {other:?}")),
                    }
                }

                let compat = CompatibilityDatabase::load_from_config_dir(&config_dir);
                let agg = StoreAggregator::with_default_providers(Some(cache_dir))
                    .map_err(|e| e.to_string())?
                    .with_compatibility_db(compat);
                let d = agg
                    .details(&package_name, StoreSource::from_source_hint(&source))
                    .await
                    .map_err(|e| e.to_string())?;
                let entry = agg.compatibility_for(&d.package_name);
                Ok(StoreDetailsInfo {
                    package_name: d.package_name,
                    title: d.title,
                    developer: d.developer,
                    summary: d.summary,
                    description: d.description,
                    version_name: d.version_name,
                    version_code: d.version_code,
                    rating: d.rating,
                    icon_url: d.icon_url,
                    cached_icon_path: None,
                    screenshot_urls: d.screenshot_urls,
                    download_size_bytes: d.download_size_bytes,
                    available_abis: d
                        .available_abis
                        .into_iter()
                        .map(|a| a.as_android_str().to_string())
                        .collect(),
                    source: d.source.as_code().to_string(),
                    compatibility: compatibility_badge_code(entry.badge).to_string(),
                    compatibility_note: entry.note,
                    recommended_gpu: entry.recommended_gpu,
                })
            },
            |res| cosmic::action::app(Message::AppDetailsLoaded(res.map(Box::new))),
        )
    }

    pub(crate) fn spawn_store_install(
        &mut self,
        package_name: String,
        source: String,
    ) -> Task<cosmic::Action<Message>> {
        let Some(instance_id) = self.resolve_target_instance_id() else {
            self.state.last_toast = Some("Kurulum için önce bir Android örneği oluşturun.".into());
            return Task::none();
        };

        self.state.store_installing_pkg = Some(package_name.clone());
        self.state.last_toast = Some(format!("'{package_name}' indiriliyor ve kuruluyor..."));
        let socket = self.paths.daemon_socket();
        let pkg_for_reply = package_name.clone();

        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&socket, "cosmodroid-ui")
                    .await
                    .map_err(|e| format!("cosmodroid-daemon bağlantısı yok: {e}"))?;
                match client
                    .call(DaemonRequest::InstallApp {
                        instance_id: instance_id.to_string(),
                        package_name: package_name.clone(),
                        source,
                    })
                    .await
                    .map_err(|e| e.to_string())?
                {
                    DaemonResponse::Ok => Ok(format!(
                        "'{package_name}' başarıyla kuruldu ve COSMIC kısayolu eklendi."
                    )),
                    DaemonResponse::Error { message, .. } => Err(message),
                    other => Err(format!("beklenmeyen daemon yanıtı: {other:?}")),
                }
            },
            move |result| {
                cosmic::action::app(Message::AppInstallFinished {
                    package_name: pkg_for_reply,
                    result,
                })
            },
        )
    }

    pub(crate) fn spawn_local_apk_install(&mut self) -> Task<cosmic::Action<Message>> {
        let raw_path = self.state.local_apk_path_input.trim().to_string();
        if raw_path.is_empty() {
            self.state.last_toast = Some("Önce bir .apk/.xapk/.apkm dosya yolu girin.".into());
            return Task::none();
        }
        let Some(instance_id) = self.resolve_target_instance_id() else {
            self.state.last_toast = Some("Kurulum için önce bir Android örneği oluşturun.".into());
            return Task::none();
        };

        let pkg_guess = Path::new(&raw_path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("local.package")
            .to_string();
        self.state.store_installing_pkg = Some(pkg_guess.clone());
        self.state.last_toast = Some(format!("Yerel paket kuruluyor: {raw_path}"));
        let socket = self.paths.daemon_socket();
        let pkg_reply = pkg_guess.clone();

        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&socket, "cosmodroid-ui")
                    .await
                    .map_err(|e| format!("cosmodroid-daemon bağlantısı yok: {e}"))?;
                match client
                    .call(DaemonRequest::InstallLocalApk {
                        instance_id: instance_id.to_string(),
                        package_name: pkg_guess,
                        apk_paths: vec![raw_path.clone()],
                        grant_permissions: true,
                    })
                    .await
                    .map_err(|e| e.to_string())?
                {
                    DaemonResponse::Ok => Ok(format!("Yerel paket başarıyla kuruldu: {raw_path}")),
                    DaemonResponse::Error { message, .. } => Err(message),
                    other => Err(format!("beklenmeyen daemon yanıtı: {other:?}")),
                }
            },
            move |result| {
                cosmic::action::app(Message::AppInstallFinished {
                    package_name: pkg_reply,
                    result,
                })
            },
        )
    }

    pub(crate) fn spawn_check_updates(&mut self) -> Task<cosmic::Action<Message>> {
        let Some(instance_id) = self.resolve_target_instance_id() else {
            self.state.last_toast =
                Some("Güncelleme denetimi için bir Android örneği seçin.".into());
            return Task::none();
        };
        self.state.checking_updates = true;
        let socket = self.paths.daemon_socket();
        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&socket, "cosmodroid-ui")
                    .await
                    .map_err(|e| format!("cosmodroid-daemon bağlantısı yok: {e}"))?;
                match client
                    .call(DaemonRequest::CheckAppUpdates {
                        instance_id: instance_id.to_string(),
                    })
                    .await
                    .map_err(|e| e.to_string())?
                {
                    DaemonResponse::AppUpdates { updates } => Ok(updates),
                    DaemonResponse::Error { message, .. } => Err(message),
                    other => Err(format!("beklenmeyen daemon yanıtı: {other:?}")),
                }
            },
            |res| cosmic::action::app(Message::UpdatesLoaded(res)),
        )
    }

    pub(crate) fn spawn_uninstall_app(
        &mut self,
        package_name: String,
    ) -> Task<cosmic::Action<Message>> {
        let Some(instance_id) = self.resolve_target_instance_id() else {
            self.state.last_toast = Some("Kaldırmak için bir Android örneği seçin.".into());
            return Task::none();
        };
        let socket = self.paths.daemon_socket();
        let pkg_reply = package_name.clone();
        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&socket, "cosmodroid-ui")
                    .await
                    .map_err(|e| format!("cosmodroid-daemon bağlantısı yok: {e}"))?;
                match client
                    .call(DaemonRequest::UninstallApp {
                        instance_id: instance_id.to_string(),
                        package_name: package_name.clone(),
                    })
                    .await
                    .map_err(|e| e.to_string())?
                {
                    DaemonResponse::Ok => Ok(format!(
                        "'{package_name}' kaldırıldı ve COSMIC kısayolu silindi."
                    )),
                    DaemonResponse::Error { message, .. } => Err(message),
                    other => Err(format!("beklenmeyen daemon yanıtı: {other:?}")),
                }
            },
            move |result| {
                cosmic::action::app(Message::AppInstallFinished {
                    package_name: pkg_reply,
                    result,
                })
            },
        )
    }

    pub(crate) fn spawn_play_auth_anonymous(&mut self) -> Task<cosmic::Action<Message>> {
        let url = self.state.dispenser_url_draft.trim().to_string();
        let dispenser_url = if url.is_empty() { None } else { Some(url) };
        let socket = self.paths.daemon_socket();

        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&socket, "cosmodroid-ui")
                    .await
                    .map_err(|e| format!("cosmodroid-daemon bağlantısı yok: {e}"))?;
                match client
                    .call(DaemonRequest::AuthenticatePlayAnonymous { dispenser_url })
                    .await
                    .map_err(|e| e.to_string())?
                {
                    DaemonResponse::PlayAuthStatus {
                        authenticated,
                        email,
                        is_anonymous,
                        dispenser_url,
                    } => Ok(PlayAuthUiState {
                        authenticated,
                        email,
                        is_anonymous,
                        dispenser_url,
                    }),
                    DaemonResponse::Error { message, .. } => Err(message),
                    other => Err(format!("beklenmeyen daemon yanıtı: {other:?}")),
                }
            },
            |res| cosmic::action::app(Message::PlayAuthUpdated(res)),
        )
    }

    pub(crate) fn spawn_play_logout(&self) -> Task<cosmic::Action<Message>> {
        let socket = self.paths.daemon_socket();
        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&socket, "cosmodroid-ui")
                    .await
                    .map_err(|e| format!("cosmodroid-daemon bağlantısı yok: {e}"))?;
                match client
                    .call(DaemonRequest::ClearPlaySession)
                    .await
                    .map_err(|e| e.to_string())?
                {
                    DaemonResponse::Ok => Ok(PlayAuthUiState::default()),
                    DaemonResponse::Error { message, .. } => Err(message),
                    other => Err(format!("beklenmeyen daemon yanıtı: {other:?}")),
                }
            },
            |res| cosmic::action::app(Message::PlayAuthUpdated(res)),
        )
    }

    /// Downloads the default Android image directly in-process via [`HttpImageManager`]
    /// (with embedded catalog fallback, multi-mirror failover, and automatic `Range` resume),
    /// streaming live MiB & MiB/s progress directly into the COSMIC UI without depending on daemon state.
    pub(crate) fn spawn_direct_image_download(&mut self) -> Task<cosmic::Action<Message>> {
        let image_id = cosmodroid_image::DEFAULT_IMAGE_ID.to_string();
        self.state.download_progress = Some(crate::state::ImageDownloadProgressUi {
            image_id: image_id.clone(),
            artifact: "catalog.json".into(),
            percent: 0,
            status_text: "Katalog alınıyor ve ayna bağlantısı kuruluyor...".into(),
        });
        let paths = self.paths.clone();
        Task::stream(cosmic::iced::stream::channel(
            32,
            move |mut output: cosmic::iced::futures::channel::mpsc::Sender<
                cosmic::Action<Message>,
            >| async move {
                let res = run_direct_catalog_download(paths, image_id, &mut output).await;
                let _ = output
                    .send(cosmic::action::app(Message::ImageDownloadFinished(res)))
                    .await;
            },
        ))
    }

    /// Restarts (or starts) the local `cosmodroid-daemon` matching this UI binary's version.
    pub(crate) fn spawn_restart_daemon(&mut self) -> Task<cosmic::Action<Message>> {
        self.state.last_toast = Some("cosmodroid-daemon yeniden başlatılıyor...".into());
        Task::perform(async move { restart_local_daemon().await }, |res| {
            cosmic::action::app(Message::DaemonRestarted(res))
        })
    }

    pub(crate) fn spawn_import_offline_image(&mut self) -> Task<cosmic::Action<Message>> {
        let raw_input = self.state.offline_bundle_path_draft.trim().to_string();
        if raw_input.is_empty() {
            self.state.last_toast = Some(
                "Önce bir .iso URL'si, yerel .iso dosyası veya EROFS klasör yolu girin.".into(),
            );
            return Task::none();
        }
        if raw_input.starts_with("http://") || raw_input.starts_with("https://") {
            self.state.download_progress = Some(crate::state::ImageDownloadProgressUi {
                image_id: "custom-iso".into(),
                artifact: raw_input.clone(),
                percent: 0,
                status_text: "Doğrudan .iso indirmesi başlatılıyor...".into(),
            });
            let paths = self.paths.clone();
            return Task::stream(cosmic::iced::stream::channel(
                32,
                move |mut output: cosmic::iced::futures::channel::mpsc::Sender<
                    cosmic::Action<Message>,
                >| async move {
                    let res = run_direct_iso_url_download(paths, raw_input, &mut output).await;
                    let _ = output
                        .send(cosmic::action::app(Message::ImageDownloadFinished(res)))
                        .await;
                },
            ));
        }

        let paths = self.paths.clone();
        Task::perform(
            async move {
                let manifest =
                    cosmodroid_image::import_offline_bundle(&paths, Path::new(&raw_input))
                        .await
                        .map_err(|e| e.to_string())?;
                Ok(format!(
                    "Yerel Android imajı '{}' doğrulandı ve kuruldu.",
                    manifest.id
                ))
            },
            |res| cosmic::action::app(Message::ImageDownloadFinished(res)),
        )
    }

    pub(crate) fn spawn_install_overlay(&mut self) -> Task<cosmic::Action<Message>> {
        let id = self.state.overlay_id_draft.trim().to_string();
        let source = self.state.overlay_source_draft.trim().to_string();
        if id.is_empty() || source.is_empty() {
            self.state.last_toast = Some("Overlay ID ve kaynak yolu/URL gereklidir.".into());
            return Task::none();
        }
        let (kind, name) = match self.state.overlay_kind_index {
            0 => ("microg".to_string(), format!("microG ({id})")),
            1 => ("arm_translator".to_string(), format!("ARM Çevirici ({id})")),
            _ => (
                "google_services".to_string(),
                format!("Google Services ({id})"),
            ),
        };
        let socket = self.paths.daemon_socket();
        let paths = self.paths.clone();

        Task::perform(
            async move {
                if let Ok(mut client) = DaemonClient::connect(&socket, "cosmodroid-ui").await {
                    return match client
                        .call(DaemonRequest::InstallOverlay {
                            id,
                            name,
                            kind,
                            version: "1.0.0".into(),
                            description: "Modüler salt-okunur EROFS eklentisi".into(),
                            source_path_or_url: source,
                            expected_sha256: None,
                            min_api: None,
                            max_api: None,
                        })
                        .await
                        .map_err(|e| e.to_string())?
                    {
                        DaemonResponse::Overlays { items } => Ok(items),
                        DaemonResponse::Error { message, .. } => Err(message),
                        other => Err(format!("beklenmeyen yanıt: {other:?}")),
                    };
                }
                let mgr =
                    cosmodroid_image::OverlayManager::new(paths).map_err(|e| e.to_string())?;
                let parsed =
                    cosmodroid_image::parse_overlay_kind(&kind).map_err(|e| e.to_string())?;
                let spec = cosmodroid_image::OverlayInstallSpec {
                    id,
                    name,
                    kind: parsed,
                    version: "1.0.0".into(),
                    description: "Modüler salt-okunur EROFS eklentisi".into(),
                    expected_sha256: None,
                    enable_on_install: true,
                    min_api: None,
                    max_api: None,
                };
                if source.starts_with("http://") || source.starts_with("https://") {
                    mgr.install_from_url(&spec, &source)
                        .await
                        .map_err(|e| e.to_string())?;
                } else {
                    mgr.install_from_local_file(&spec, Path::new(&source))
                        .await
                        .map_err(|e| e.to_string())?;
                }
                list_local_overlay_summaries(&mgr)
            },
            |res| cosmic::action::app(Message::OverlaysUpdated(res)),
        )
    }

    pub(crate) fn spawn_toggle_overlay(
        &self,
        id: String,
        enabled: bool,
    ) -> Task<cosmic::Action<Message>> {
        let socket = self.paths.daemon_socket();
        let paths = self.paths.clone();
        Task::perform(
            async move {
                if let Ok(mut client) = DaemonClient::connect(&socket, "cosmodroid-ui").await {
                    return match client
                        .call(DaemonRequest::SetOverlayEnabled { id, enabled })
                        .await
                        .map_err(|e| e.to_string())?
                    {
                        DaemonResponse::Overlays { items } => Ok(items),
                        DaemonResponse::Error { message, .. } => Err(message),
                        other => Err(format!("beklenmeyen yanıt: {other:?}")),
                    };
                }
                let mgr =
                    cosmodroid_image::OverlayManager::new(paths).map_err(|e| e.to_string())?;
                mgr.set_enabled(&id, enabled).map_err(|e| e.to_string())?;
                list_local_overlay_summaries(&mgr)
            },
            |res| cosmic::action::app(Message::OverlaysUpdated(res)),
        )
    }

    pub(crate) fn spawn_remove_overlay(&self, id: String) -> Task<cosmic::Action<Message>> {
        let socket = self.paths.daemon_socket();
        let paths = self.paths.clone();
        Task::perform(
            async move {
                if let Ok(mut client) = DaemonClient::connect(&socket, "cosmodroid-ui").await {
                    return match client
                        .call(DaemonRequest::RemoveOverlay { id })
                        .await
                        .map_err(|e| e.to_string())?
                    {
                        DaemonResponse::Overlays { items } => Ok(items),
                        DaemonResponse::Error { message, .. } => Err(message),
                        other => Err(format!("beklenmeyen yanıt: {other:?}")),
                    };
                }
                let mgr =
                    cosmodroid_image::OverlayManager::new(paths).map_err(|e| e.to_string())?;
                mgr.remove(&id).map_err(|e| e.to_string())?;
                list_local_overlay_summaries(&mgr)
            },
            |res| cosmic::action::app(Message::OverlaysUpdated(res)),
        )
    }

    pub(crate) fn spawn_verify_image(&self, image_id: String) -> Task<cosmic::Action<Message>> {
        let paths = self.paths.clone();
        Task::perform(
            async move {
                let mgr = cosmodroid_image::HttpImageManager::new(paths.clone())
                    .map_err(|e| e.to_string())?;
                let manifest = mgr
                    .load_installed_manifest(&image_id)
                    .map_err(|e| e.to_string())?;
                cosmodroid_image::verify_installed_image(&paths, &manifest)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(format!("'{image_id}' SHA-256 doğrulaması başarılı."))
            },
            |res| cosmic::action::app(Message::ImageDownloadFinished(res)),
        )
    }

    pub(crate) fn spawn_remove_image(&self, image_id: String) -> Task<cosmic::Action<Message>> {
        let socket = self.paths.daemon_socket();
        let paths = self.paths.clone();
        Task::perform(
            async move {
                if let Ok(mut client) = DaemonClient::connect(&socket, "cosmodroid-ui").await {
                    return match client
                        .call(DaemonRequest::RemoveImage {
                            image_id: image_id.clone(),
                        })
                        .await
                        .map_err(|e| e.to_string())?
                    {
                        DaemonResponse::Ok => Ok(format!("'{image_id}' imajı silindi.")),
                        DaemonResponse::Error { message, .. } => Err(message),
                        other => Err(format!("beklenmeyen yanıt: {other:?}")),
                    };
                }
                let repo = cosmodroid_core::ConfigRepository::new(paths.clone());
                let in_use = repo
                    .list_instances()
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .any(|i| i.image_id == image_id);
                if in_use {
                    return Err(format!(
                        "'{image_id}' aktif bir VM örneği tarafından kullanılıyor."
                    ));
                }
                let mgr =
                    cosmodroid_image::HttpImageManager::new(paths).map_err(|e| e.to_string())?;
                mgr.remove_image(&image_id).map_err(|e| e.to_string())?;
                Ok(format!("'{image_id}' imajı silindi."))
            },
            |res| cosmic::action::app(Message::ImageDownloadFinished(res)),
        )
    }

    pub(crate) fn spawn_prune_images(&self) -> Task<cosmic::Action<Message>> {
        let socket = self.paths.daemon_socket();
        let paths = self.paths.clone();
        Task::perform(
            async move {
                if let Ok(mut client) = DaemonClient::connect(&socket, "cosmodroid-ui").await {
                    return match client
                        .call(DaemonRequest::PruneImages)
                        .await
                        .map_err(|e| e.to_string())?
                    {
                        DaemonResponse::PrunedImages { removed_ids } => {
                            Ok(if removed_ids.is_empty() {
                                "Kullanılmayan Android imajı bulunamadı.".into()
                            } else {
                                format!("{} kullanılmayan imaj temizlendi.", removed_ids.len())
                            })
                        }
                        DaemonResponse::Error { message, .. } => Err(message),
                        other => Err(format!("beklenmeyen yanıt: {other:?}")),
                    };
                }
                let repo = cosmodroid_core::ConfigRepository::new(paths.clone());
                let used: std::collections::HashSet<String> = repo
                    .list_instances()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|i| i.image_id)
                    .collect();
                let mgr =
                    cosmodroid_image::HttpImageManager::new(paths).map_err(|e| e.to_string())?;
                let mut count = 0usize;
                for m in mgr.list_installed_manifests().map_err(|e| e.to_string())? {
                    if !used.contains(&m.id) && matches!(mgr.remove_image(&m.id), Ok(true)) {
                        count += 1;
                    }
                }
                Ok(if count == 0 {
                    "Kullanılmayan Android imajı bulunamadı.".into()
                } else {
                    format!("{count} kullanılmayan imaj temizlendi.")
                })
            },
            |res| cosmic::action::app(Message::ImageDownloadFinished(res)),
        )
    }

    pub(crate) fn spawn_clone_instance(
        &self,
        source_id: uuid::Uuid,
    ) -> Task<cosmic::Action<Message>> {
        let socket = self.paths.daemon_socket();
        let paths = self.paths.clone();
        Task::perform(
            async move {
                if let Ok(mut client) = DaemonClient::connect(&socket, "cosmodroid-ui").await {
                    return match client
                        .call(DaemonRequest::CloneInstance {
                            source_id: source_id.to_string(),
                            new_name: String::new(),
                        })
                        .await
                        .map_err(|e| e.to_string())?
                    {
                        DaemonResponse::InstanceCreated { summary } => {
                            Ok(format!("'{}' CoW klonu oluşturuldu.", summary.name))
                        }
                        DaemonResponse::Error { message, .. } => Err(message),
                        other => Err(format!("beklenmeyen yanıt: {other:?}")),
                    };
                }
                let repo = cosmodroid_core::ConfigRepository::new(paths.clone());
                let src = repo.get_instance(source_id).map_err(|e| e.to_string())?;
                let cid = repo.allocate_next_vsock_cid().map_err(|e| e.to_string())?;
                let mut cloned = cosmodroid_core::InstanceConfig::new_default(
                    format!("{} (Klon)", src.name),
                    src.image_id,
                    cid,
                );
                cloned.display = src.display;
                cloned.device_profile = src.device_profile;
                cloned.resources = src.resources;
                cloned.disabled_overlays = src.disabled_overlays;
                repo.save_instance(&cloned).map_err(|e| e.to_string())?;
                let src_disk = paths.instance_dir(source_id).join("userdata.qcow2");
                if src_disk.is_file() {
                    let dst_disk = paths.instance_dir(cloned.id).join("userdata.qcow2");
                    let _ = tokio::fs::copy(&src_disk, &dst_disk).await;
                }
                Ok(format!("'{}' klonu oluşturuldu.", cloned.name))
            },
            |res| cosmic::action::app(Message::InstancesReloaded(res)),
        )
    }

    pub(crate) fn spawn_reset_instance(
        &self,
        instance_id: uuid::Uuid,
    ) -> Task<cosmic::Action<Message>> {
        let socket = self.paths.daemon_socket();
        let paths = self.paths.clone();
        Task::perform(
            async move {
                if let Ok(mut client) = DaemonClient::connect(&socket, "cosmodroid-ui").await {
                    return match client
                        .call(DaemonRequest::ResetInstance {
                            instance_id: instance_id.to_string(),
                        })
                        .await
                        .map_err(|e| e.to_string())?
                    {
                        DaemonResponse::Ok => {
                            Ok("Örnek fabrika ayarlarına sıfırlandı (userdata temizlendi).".into())
                        }
                        DaemonResponse::Error { message, .. } => Err(message),
                        other => Err(format!("beklenmeyen yanıt: {other:?}")),
                    };
                }
                let disk = paths.instance_dir(instance_id).join("userdata.qcow2");
                if disk.exists() {
                    tokio::fs::remove_file(&disk)
                        .await
                        .map_err(|e| e.to_string())?;
                }
                Ok("Örnek fabrika ayarlarına sıfırlandı (userdata temizlendi).".into())
            },
            |res| cosmic::action::app(Message::InstancesReloaded(res)),
        )
    }

    pub(crate) fn spawn_set_personal_play_session(&mut self) -> Task<cosmic::Action<Message>> {
        let email = self.state.play_email_draft.trim().to_string();
        let auth_token = self.state.play_token_draft.trim().to_string();
        let gsf_id = self.state.play_gsf_id_draft.trim().to_string();
        if email.is_empty() || auth_token.is_empty() || gsf_id.is_empty() {
            self.state.last_toast =
                Some("E-posta, Auth/AAS Token ve GSF ID alanlarının tamamı gereklidir.".into());
            return Task::none();
        }
        let socket = self.paths.daemon_socket();
        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&socket, "cosmodroid-ui")
                    .await
                    .map_err(|e| format!("cosmodroid-daemon bağlantısı yok: {e}"))?;
                match client
                    .call(DaemonRequest::SetPlaySession {
                        email,
                        auth_token,
                        gsf_id,
                    })
                    .await
                    .map_err(|e| e.to_string())?
                {
                    DaemonResponse::PlayAuthStatus {
                        authenticated,
                        email,
                        is_anonymous,
                        dispenser_url,
                    } => Ok(PlayAuthUiState {
                        authenticated,
                        email,
                        is_anonymous,
                        dispenser_url,
                    }),
                    DaemonResponse::Error { message, .. } => Err(message),
                    other => Err(format!("beklenmeyen daemon yanıtı: {other:?}")),
                }
            },
            |res| cosmic::action::app(Message::PlayAuthUpdated(res)),
        )
    }

    pub(crate) fn spawn_refresh_guest_apps(&mut self) -> Task<cosmic::Action<Message>> {
        let Some(instance_id) = self.resolve_target_instance_id() else {
            return Task::none();
        };
        self.state.loading_guest_apps = true;
        let socket = self.paths.daemon_socket();
        Task::perform(
            async move {
                let mut client = DaemonClient::connect(&socket, "cosmodroid-ui")
                    .await
                    .map_err(|e| format!("cosmodroid-daemon bağlantısı yok: {e}"))?;
                match client
                    .call(DaemonRequest::ListGuestApps {
                        instance_id: instance_id.to_string(),
                        include_system: false,
                    })
                    .await
                    .map_err(|e| e.to_string())?
                {
                    DaemonResponse::GuestApps { apps } => Ok(apps),
                    DaemonResponse::Error { message, .. } => Err(message),
                    other => Err(format!("beklenmeyen daemon yanıtı: {other:?}")),
                }
            },
            |res| cosmic::action::app(Message::GuestAppsLoaded(res)),
        )
    }

    pub(crate) fn spawn_launch_guest_app(
        &mut self,
        package_name: String,
    ) -> Task<cosmic::Action<Message>> {
        let Some(instance_id) = self.ensure_default_engine_instance() else {
            self.state.last_toast =
                Some("Uygulama açmak için önce Android sistem motoru imajını indirin.".into());
            return Task::none();
        };

        let label = self.state.app_label_for(&package_name);
        self.state.global_config.record_app_launch(&package_name);
        self.persist_global_config();
        self.state
            .open_or_focus_app_tab(&package_name, label.clone());
        self.state.viewport.active_app_package = Some(package_name.clone());
        self.state.viewport.active_app_label = Some(label.clone());
        self.state.viewport.reveal_raw_viewport = false;
        self.state.viewport.last_app_launched_at = Some(std::time::Instant::now());
        self.maybe_auto_apply_game_profile(&package_name);
        self.activate_section(crate::state::AppSection::Instances);
        self.attach_vnc_if_available(instance_id);

        let rt_state = self.state.runtime_state_for(instance_id).to_string();
        let ready = self.state.active_boot_completed()
            || self.state.viewport.reveal_raw_viewport
            || self.state.global_config.show_raw_boot_screen;

        if rt_state == "stopped" {
            self.state.viewport.pending_launch_package = Some(package_name);
            self.state.viewport.boot_completed = false;
            self.state.viewport.boot_started_at = Some(std::time::Instant::now());
            self.state.last_toast = Some(if self.state.active_has_hibernate_state() {
                format!("Anında Açılış (2 sn) — '{label}' uyandırılıyor...")
            } else {
                format!("Motor başlatılıyor — '{label}' hazır olur olmaz açılacak.")
            });
            return self.spawn_silent_engine_start(instance_id);
        }

        if !ready && rt_state != "paused" {
            self.state.viewport.pending_launch_package = Some(package_name);
            self.state.last_toast = Some(format!(
                "Android motoru hazırlanıyor — '{label}' hazır olur olmaz açılacak."
            ));
            return Task::none();
        }

        let waking_from_sleep = rt_state == "paused";
        self.state.viewport.pending_launch_package = None;
        self.state.last_toast = Some(if waking_from_sleep {
            format!("Eco-Uykudan uyandırılıyor — '{label}' açılıyor...")
        } else {
            format!("'{label}' başlatılıyor...")
        });
        let socket = self.paths.daemon_socket();
        let pkg_reply = package_name.clone();
        let launch_task = Task::perform(
            async move {
                let mut client = DaemonClient::connect(&socket, "cosmodroid-ui")
                    .await
                    .map_err(|e| format!("cosmodroid-daemon bağlantısı yok: {e}"))?;
                if waking_from_sleep {
                    let _ = client
                        .call(DaemonRequest::ResumeInstance {
                            instance_id: instance_id.to_string(),
                        })
                        .await;
                    tokio::time::sleep(Duration::from_millis(120)).await;
                }
                match client
                    .call(DaemonRequest::LaunchApp {
                        instance_id: instance_id.to_string(),
                        package_name: package_name.clone(),
                        single_window: false,
                    })
                    .await
                    .map_err(|e| e.to_string())?
                {
                    DaemonResponse::Ok => Ok(format!("'{label}' açıldı.")),
                    DaemonResponse::Error { message, .. } => Err(message),
                    other => Err(format!("beklenmeyen daemon yanıtı: {other:?}")),
                }
            },
            move |res| {
                cosmic::action::app(Message::GuestAppLaunched {
                    package_name: pkg_reply,
                    result: res,
                })
            },
        );

        if self.state.viewport.last_guest_resize_sent.is_none() {
            let fit_task = self.spawn_fit_guest_display(false);
            return Task::batch([launch_task, fit_task]);
        }
        launch_task
    }

    /// Asynchronously fetches and caches real PNG app icons for featured F-Droid apps
    /// and live search results so Store tiles display crisp icons without blocking the UI.
    pub(crate) fn spawn_fetch_store_icons(
        &self,
        entries: Vec<(String, Option<String>, bool)>,
    ) -> Task<cosmic::Action<Message>> {
        if entries.is_empty() {
            return Task::none();
        }
        let cache_dir = self.paths.store_cache_dir();
        Task::perform(
            async move {
                let Ok(cache) = cosmodroid_store::IconCache::in_store_cache(&cache_dir) else {
                    return Vec::new();
                };
                let fdroid = cosmodroid_store::FDroidProvider::new().ok();
                let mut resolved = Vec::new();
                for (pkg, icon_url, is_fdroid) in entries.into_iter().take(16) {
                    if let Some(existing) = cache.existing_icon_path(&pkg) {
                        resolved.push((pkg, existing));
                        continue;
                    }
                    let mut url_opt = icon_url;
                    if url_opt.is_none()
                        && is_fdroid
                        && let Some(ref provider) = fdroid
                    {
                        use cosmodroid_store::AppStoreProvider;
                        if let Ok(hits) = provider.search(&pkg, 5).await
                            && let Some(hit) = hits.into_iter().find(|h| h.package_name == pkg)
                        {
                            url_opt = hit.icon_url;
                        }
                    }
                    if let Some(url) = url_opt
                        && let Ok(path) = cache.ensure_icon(&pkg, &url).await
                    {
                        resolved.push((pkg, path));
                    }
                }
                resolved
            },
            |icons| cosmic::action::app(Message::StoreIconsFetched(icons)),
        )
    }

    pub(crate) fn resolve_target_instance_id(&self) -> Option<uuid::Uuid> {
        self.state
            .viewport
            .active_instance_id
            .or_else(|| self.state.instances.first().map(|i| i.id))
    }
}

pub(crate) fn list_local_overlay_summaries(
    mgr: &cosmodroid_image::OverlayManager,
) -> Result<Vec<cosmodroid_proto::OverlaySummary>, String> {
    let records = mgr.list().map_err(|e| e.to_string())?;
    Ok(records
        .into_iter()
        .map(|r| cosmodroid_proto::OverlaySummary {
            id: r.id,
            name: r.name,
            kind: cosmodroid_image::overlay_kind_code(r.kind).to_string(),
            version: r.version,
            description: r.description,
            size_bytes: r.size_bytes,
            enabled: r.enabled,
            min_api: r.min_api,
            max_api: r.max_api,
        })
        .collect())
}

#[allow(clippy::ptr_arg)]
fn daemon_event_stream(
    socket: &PathBuf,
) -> std::pin::Pin<Box<dyn futures_util::Stream<Item = Message> + Send>> {
    let socket = socket.clone();
    Box::pin(cosmic::iced::stream::channel(
        32,
        move |mut output: cosmic::iced::futures::channel::mpsc::Sender<Message>| async move {
            loop {
                if let Ok(mut client) = DaemonClient::connect(&socket, "cosmodroid-ui-events").await
                    && client.subscribe_events().await.is_ok()
                {
                    while let Ok(Some(evt)) = client.next_event().await {
                        if output
                            .send(Message::DaemonEventReceived(evt))
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        },
    ))
}

#[derive(Clone)]
struct DisplayStreamKey {
    dbus_socket: Option<PathBuf>,
    vnc_socket: Option<PathBuf>,
    target_fps: std::sync::Arc<std::sync::atomic::AtomicU32>,
    replay_buffer: crate::media_capture::SharedReplayBuffer,
}

impl std::hash::Hash for DisplayStreamKey {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.dbus_socket.hash(state);
        self.vnc_socket.hash(state);
    }
}

fn adaptive_event_stream(
    key: &DisplayStreamKey,
) -> std::pin::Pin<Box<dyn futures_util::Stream<Item = Message> + Send>> {
    use futures_util::StreamExt;
    Box::pin(
        crate::dbus_display::adaptive_display_stream(
            key.dbus_socket.clone(),
            key.vnc_socket.clone(),
            std::sync::Arc::clone(&key.target_fps),
            std::sync::Arc::clone(&key.replay_buffer),
        )
        .map(Message::VncEvent),
    )
}

async fn run_direct_catalog_download(
    paths: cosmodroid_core::CosmoDroidPaths,
    requested_id: String,
    output: &mut cosmic::iced::futures::channel::mpsc::Sender<cosmic::Action<Message>>,
) -> Result<String, String> {
    use cosmodroid_image::ImageManager;

    let mgr = cosmodroid_image::HttpImageManager::new(paths).map_err(|e| e.to_string())?;
    let catalog = mgr.fetch_catalog().await.map_err(|e| e.to_string())?;
    let manifest = catalog
        .iter()
        .find(|m| m.id == requested_id)
        .or_else(|| {
            catalog
                .iter()
                .find(|m| m.channel == cosmodroid_core::ImageChannel::Stable)
                .or_else(|| catalog.first())
        })
        .cloned()
        .ok_or_else(|| format!("katalogda '{requested_id}' imajı bulunamadı"))?;

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let active_id = manifest.id.clone();
    let display_name = manifest.name.clone();
    let download_fut = mgr.install_image_with_progress(&manifest, Some(tx));
    let forward_fut = forward_download_progress(&mut rx, active_id, output);
    let (res, ()) = tokio::join!(download_fut, forward_fut);
    res.map_err(|e| e.to_string())?;
    Ok(format!(
        "{display_name} indirildi ve SHA-256 ile doğrulandı."
    ))
}

async fn run_direct_iso_url_download(
    paths: cosmodroid_core::CosmoDroidPaths,
    url: String,
    output: &mut cosmic::iced::futures::channel::mpsc::Sender<cosmic::Action<Message>>,
) -> Result<String, String> {
    let mgr = cosmodroid_image::HttpImageManager::new(paths).map_err(|e| e.to_string())?;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let download_fut = mgr.install_iso_from_url(&url, Some(tx));
    let forward_fut = forward_download_progress(&mut rx, "custom-iso".into(), output);
    let (res, ()) = tokio::join!(download_fut, forward_fut);
    let manifest = res.map_err(|e| e.to_string())?;
    Ok(format!(
        "Özel Android ISO '{}' indirildi ve kuruldu.",
        manifest.id
    ))
}

async fn forward_download_progress(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<cosmodroid_image::DownloadProgress>,
    image_id: String,
    output: &mut cosmic::iced::futures::channel::mpsc::Sender<cosmic::Action<Message>>,
) {
    let started_at = std::time::Instant::now();
    let mut initial_bytes: Option<u64> = None;

    while let Some(prog) = rx.recv().await {
        let base = *initial_bytes.get_or_insert(prog.downloaded_bytes);
        let delta = prog.downloaded_bytes.saturating_sub(base);
        let elapsed_ms = started_at.elapsed().as_millis().max(1);
        let speed_tenths =
            u64::try_from(u128::from(delta).saturating_mul(10) / elapsed_ms.saturating_mul(1024))
                .unwrap_or(0);
        let percent = prog
            .downloaded_bytes
            .saturating_mul(100)
            .checked_div(prog.total_bytes)
            .map_or(0, |v| u8::try_from(v.min(100)).unwrap_or(100));

        let status_text = if prog.total_bytes > 0 && prog.downloaded_bytes >= prog.total_bytes {
            format!(
                "SHA-256 doğrulanıyor: {} ({})",
                prog.artifact_filename,
                format_bytes(prog.total_bytes)
            )
        } else if prog.total_bytes > 0 {
            format!(
                "{} / {} • {}.{} MiB/s",
                format_bytes(prog.downloaded_bytes),
                format_bytes(prog.total_bytes),
                speed_tenths / 10,
                speed_tenths % 10
            )
        } else {
            format!(
                "{} indirildi • {}.{} MiB/s",
                format_bytes(prog.downloaded_bytes),
                speed_tenths / 10,
                speed_tenths % 10
            )
        };

        let _ = output
            .send(cosmic::action::app(Message::ImageDownloadProgress(
                crate::state::ImageDownloadProgressUi {
                    image_id: image_id.clone(),
                    artifact: prog.artifact_filename,
                    percent,
                    status_text,
                },
            )))
            .await;
    }
}

async fn restart_local_daemon() -> Result<String, String> {
    restart_local_daemon_from(None, cosmodroid_core::APP_VERSION).await
}

pub(crate) async fn restart_local_daemon_from(
    preferred_bin_dir: Option<PathBuf>,
    version_label: &str,
) -> Result<String, String> {
    use std::process::Stdio;
    use tokio::process::Command;

    let _ = Command::new("systemctl")
        .args([
            "--user",
            "import-environment",
            "WAYLAND_DISPLAY",
            "DISPLAY",
            "XDG_RUNTIME_DIR",
        ])
        .status()
        .await;
    let _ = Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .status()
        .await;
    let _ = Command::new("pkill")
        .args(["-f", "cosmodroid-daemon"])
        .status()
        .await;
    tokio::time::sleep(Duration::from_millis(250)).await;

    let sysd = Command::new("systemctl")
        .args(["--user", "restart", "cosmodroid-daemon.service"])
        .status()
        .await;
    if sysd.is_ok_and(|s| s.success()) {
        tokio::time::sleep(Duration::from_millis(350)).await;
        return Ok(format!(
            "cosmodroid-daemon (v{version_label}) systemd üzerinden yeniden başlatıldı."
        ));
    }

    let candidate = preferred_bin_dir
        .map(|d| d.join("cosmodroid-daemon"))
        .filter(|p| p.is_file())
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.join("cosmodroid-daemon")))
                .filter(|p| p.is_file())
        })
        .unwrap_or_else(|| PathBuf::from("cosmodroid-daemon"));

    Command::new(&candidate)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("{} başlatılamadı: {e}", candidate.display()))?;
    tokio::time::sleep(Duration::from_millis(400)).await;
    Ok(format!(
        "cosmodroid-daemon (v{version_label}) yeniden başlatıldı."
    ))
}

fn format_bytes(bytes: u64) -> String {
    const MIB: u64 = 1024 * 1024;
    if bytes >= MIB {
        let tenths = bytes.saturating_mul(10) / MIB;
        format!("{}.{} MiB", tenths / 10, tenths % 10)
    } else if bytes >= 1024 {
        format!("{} KiB", bytes / 1024)
    } else {
        format!("{bytes} B")
    }
}
