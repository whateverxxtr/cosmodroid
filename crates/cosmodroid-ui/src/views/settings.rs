//! Settings, Google Play Session & Region, and Live System Diagnostics (`cosmodroid-doctor`) view.

use cosmic::Element;
use cosmic::iced::{Alignment, Length};
use cosmic::widget;
use cosmodroid_doctor::ReadinessLevel;

use crate::app::Message;
use crate::state::UiState;
use crate::views::{cosmic_card, h_spacer};

pub fn view(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let mut col = widget::column::with_capacity(8).spacing(sp.space_m);

    col = col.push(
        widget::row::with_capacity(3)
            .push(widget::text::title2("Ayarlar ve Sistem Teşhisi"))
            .push(h_spacer())
            .push(widget::button::standard("Sistemi Yeniden Tara").on_press(Message::RunDoctor))
            .align_y(Alignment::Center),
    );

    col = col.push(cosmic_theme_card(state));
    col = col.push(gpu_and_gaming_engine_card(state));
    col = col.push(media_hardware_bridge_card(state));
    col = col.push(engine_and_instances_card(state));
    col = col.push(github_updater_card(state));
    col = col.push(release_tools_card(state));
    col = col.push(global_preferences_section(state));
    col = col.push(installed_images_and_channel_card(state));
    col = col.push(modular_overlays_card(state));
    col = col.push(play_store_auth_card(state));
    col = col.push(doctor_report_card(state));

    widget::scrollable(
        widget::container(col)
            .padding(sp.space_l)
            .width(Length::Fill),
    )
    .height(Length::Fill)
    .into()
}

fn gpu_and_gaming_engine_card(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let cfg = &state.global_config;

    let fps_row = widget::row::with_capacity(5)
        .push(widget::text::body("Hedef Yenileme Hızı:"))
        .push(fps_chip("60 FPS", cfg.target_fps <= 60, 60))
        .push(fps_chip(
            "90 FPS",
            cfg.target_fps > 60 && cfg.target_fps <= 90,
            90,
        ))
        .push(fps_chip("120 FPS", cfg.target_fps > 90, 120))
        .push(h_spacer())
        .push(widget::text::caption(format!(
            "Aktif Aktarım: {}",
            state.viewport.transport.label()
        )))
        .spacing(sp.space_xs)
        .align_y(Alignment::Center);

    let cas_row = widget::row::with_capacity(5)
        .push(widget::text::body(
            "AMD FidelityFX CAS Keskinleştirme (GPU):",
        ))
        .push(cas_chip("Kapalı", cfg.cas_sharpness == 0, 0))
        .push(cas_chip(
            "%35 (Hafif)",
            (1..=50).contains(&cfg.cas_sharpness),
            35,
        ))
        .push(cas_chip(
            "%65 (Dengeli)",
            (51..=80).contains(&cfg.cas_sharpness),
            65,
        ))
        .push(cas_chip("%95 (Ultra)", cfg.cas_sharpness > 80, 95))
        .spacing(sp.space_xs)
        .align_y(Alignment::Center);

    let toggles = widget::column::with_capacity(5)
        .push(stage4_toggle_row(
            "wgpu Kalıcı GPU Doku & CAS WGSL Shader Motoru (60–120 FPS, sıfır atlas kopyası)",
            cfg.use_wgpu_gpu_viewport,
            Message::SetUseWgpuGpuViewport,
        ))
        .push(stage4_toggle_row(
            "QEMU D-Bus GPU (DMA-BUF / GL) ekran köprüsünü tercih et (desteklenmezse otomatik GL/RFB)",
            cfg.prefer_dbus_gpu_display,
            Message::SetPreferDbusGpuDisplay,
        ))
        .push(stage4_toggle_row(
            "Oyun içi dinamik merkez nişangâhı göster (FPS modu / F1 kilitliyken)",
            cfg.show_fps_crosshair,
            Message::SetShowFpsCrosshair,
        ))
        .push(stage4_toggle_row(
            "Son 30 saniye klip döngü tamponunu açık tut (F10 ile ~/Videos/CosmoDroid/Clips kaydı)",
            cfg.enable_replay_buffer,
            Message::SetEnableReplayBuffer,
        ))
        .push(stage4_toggle_row(
            "Bilinen oyunlar açılırken hazır 120 FPS Keymapper profilini otomatik uygula",
            cfg.auto_apply_game_profile,
            Message::SetAutoApplyGameProfile,
        ))
        .spacing(sp.space_xxs);

    let quick_actions = widget::row::with_capacity(4)
        .push(widget::button::standard("Ekran Görüntüsü (F9)").on_press(Message::CaptureScreenshot))
        .push(widget::button::standard("Son 30 sn Klip (F10)").on_press(Message::SaveReplayClip))
        .push(
            widget::button::suggested("Canlı HUD Düzenle (F2)")
                .on_press(Message::ToggleKeymapHudEdit),
        )
        .spacing(sp.space_xs);

    cosmic_card(
        widget::column::with_capacity(6)
            .push(widget::text::title4(
                "60–120 FPS GPU Motoru, CAS Keskinleştirme & Pro Oyuncu Paketi",
            ))
            .push(fps_row)
            .push(cas_row)
            .push(toggles)
            .push(quick_actions)
            .spacing(sp.space_xs),
    )
}

fn stage4_toggle_row<'a>(
    label: &'a str,
    checked: bool,
    on_toggle: impl Fn(bool) -> Message + 'a,
) -> Element<'a, Message> {
    widget::row::with_capacity(3)
        .push(widget::text::caption(label))
        .push(h_spacer())
        .push(widget::toggler(checked).on_toggle(on_toggle))
        .spacing(cosmic::theme::spacing().space_xs)
        .align_y(Alignment::Center)
        .into()
}

fn fps_chip(label: &str, selected: bool, fps: u32) -> Element<'_, Message> {
    if selected {
        widget::button::suggested(label)
            .on_press(Message::SetTargetFps(fps))
            .into()
    } else {
        widget::button::standard(label)
            .on_press(Message::SetTargetFps(fps))
            .into()
    }
}

fn cas_chip(label: &str, selected: bool, value: u8) -> Element<'_, Message> {
    if selected {
        widget::button::suggested(label)
            .on_press(Message::SetCasSharpness(value))
            .into()
    } else {
        widget::button::standard(label)
            .on_press(Message::SetCasSharpness(value))
            .into()
    }
}

fn media_hardware_bridge_card(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let media = &state.host_media;
    let active_inst = state
        .viewport
        .active_instance_id
        .and_then(|id| state.instances.iter().find(|i| i.id == id))
        .or_else(|| state.instances.first());

    let audio_enabled = active_inst.is_none_or(|i| i.enable_audio);
    let mic_enabled = active_inst.is_none_or(|i| i.enable_microphone);
    let selected_cam = active_inst.and_then(|i| i.webcam_device.as_deref());

    let header = widget::row::with_capacity(4)
        .push(widget::text::title4(
            "Mikrofon, Hoparlör, Webcam & Sistem Tepsisi Köprüsü",
        ))
        .push(h_spacer())
        .push(widget::text::caption(format!(
            "Ses: {} • Mikrofon: {} • Tepsi: {}",
            media.audio_backend,
            if media.microphone_available {
                "Hazır"
            } else {
                "Yok"
            },
            if media.tray_registered {
                "COSMIC Bağlı"
            } else {
                "Beklemede"
            }
        )))
        .push(widget::button::standard("Donanımı Tara").on_press(Message::RefreshHostMediaDevices))
        .spacing(sp.space_xs)
        .align_y(Alignment::Center);

    let toggles = widget::row::with_capacity(6)
        .push(widget::text::body("Hoparlör (PipeWire 48 kHz)"))
        .push(widget::toggler(audio_enabled).on_toggle(Message::ToggleActiveAudio))
        .push(widget::space().width(Length::Fixed(16.0)))
        .push(widget::text::body("Mikrofon (Oyun içi sesli sohbet)"))
        .push(widget::toggler(mic_enabled).on_toggle(Message::ToggleActiveMicrophone))
        .spacing(sp.space_xs)
        .align_y(Alignment::Center);

    let mut cam_row = widget::row::with_capacity(media.webcams.len() + 2)
        .push(widget::text::caption("Linux V4L2/USB Webcam:"))
        .push(
            if selected_cam.is_none() {
                widget::button::suggested("Kapalı")
            } else {
                widget::button::standard("Kapalı")
            }
            .on_press(Message::SelectActiveWebcam(None)),
        )
        .spacing(sp.space_xs)
        .align_y(Alignment::Center);

    for cam in &media.webcams {
        let key = cam
            .usb_id
            .clone()
            .unwrap_or_else(|| cam.device_path.clone());
        let is_selected =
            selected_cam == Some(key.as_str()) || selected_cam == Some(cam.device_path.as_str());
        let label = match &cam.usb_id {
            Some(usb) => format!("{} ({usb})", cam.name),
            None => format!("{} ({})", cam.name, cam.device_path),
        };
        let btn = if is_selected {
            widget::button::suggested(label)
        } else {
            widget::button::standard(label)
        }
        .on_press(Message::SelectActiveWebcam(Some(key)));
        cam_row = cam_row.push(btn);
    }

    let mut col = widget::column::with_capacity(5)
        .push(header)
        .push(widget::text::caption(
            "PipeWire çift yönlü ses/mikrofon PUBG/Discord aramalarında çalışır; seçilen USB UVC kamera çalışan Android'e anında (hot-plug) aktarılır.",
        ))
        .push(toggles)
        .push(cam_row)
        .spacing(sp.space_xs);

    if media.webcams.is_empty() {
        col = col.push(widget::text::caption(
            "Bağlı /dev/video* USB webcam algılanmadı — bir kamera bağladıktan sonra 'Donanımı Tara'ya tıklayın.",
        ));
    }

    cosmic_card(col)
}

fn github_updater_card(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let upd = &state.updater;

    let header_row = widget::row::with_capacity(3)
        .push(widget::text::title4(
            "GitHub Sürüm Güncelleyici (Self-Updater)",
        ))
        .push(h_spacer())
        .push(widget::text::caption(format!(
            "Yüklü sürüm: v{}",
            cosmodroid_core::APP_VERSION
        )))
        .align_y(Alignment::Center);

    let repo_row = widget::row::with_capacity(3)
        .push(
            widget::text_input("GitHub deposu (owner/repo)", &upd.github_repo_draft)
                .on_input(Message::GithubRepoDraftChanged)
                .width(Length::Fill),
        )
        .push(widget::button::standard("Depoyu Kaydet").on_press(Message::SaveGithubRepo))
        .push(
            widget::button::suggested(if upd.checking {
                "Denetleniyor..."
            } else {
                "Güncellemeleri Denetle"
            })
            .on_press(Message::CheckSelfUpdate),
        )
        .spacing(sp.space_xs)
        .align_y(Alignment::Center);

    let startup_row = widget::row::with_capacity(2)
        .push(widget::text::caption(
            "GitHub güncellemelerini açılışta ve arka planda (5 dk) otomatik denetle",
        ))
        .push(h_spacer())
        .push(
            widget::toggler(state.global_config.check_app_updates_on_startup)
                .on_toggle(Message::SetCheckAppUpdatesOnStartup),
        )
        .align_y(Alignment::Center);

    let mut col = widget::column::with_capacity(7)
        .push(header_row)
        .push(widget::text::caption(
            "GitHub deponuzun main dalına her değişiklik yapıldığında yeni vX.Y.Z sürümü otomatik yayınlanır; CosmoDroid SHA-256 doğrulamalı paketi indirip kurulu ikilileri atomik günceller.",
        ))
        .push(repo_row)
        .push(startup_row)
        .spacing(sp.space_xs);

    if let Some(info) = &upd.latest_check {
        col = col.push(github_update_result_block(info, upd.applying));
    }

    if let Some(note) = &upd.last_applied_note {
        col = col.push(widget::text::caption(note));
    }

    if let Some(ver) = &upd.last_applied_version {
        col = col.push(
            widget::button::suggested(format!("Yeni Sürümü Şimdi Başlat (v{ver})"))
                .on_press(Message::RelaunchApp),
        );
    }

    cosmic_card(col)
}

fn github_update_result_block(
    info: &cosmodroid_proto::AppUpdateCheckInfo,
    applying: bool,
) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let status_line = if info.update_available {
        format!(
            "Yeni sürüm bulundu ({}): v{} -> v{} • Paket: {} ({})",
            info.github_repo,
            info.current_version,
            info.latest_version,
            info.asset_name.as_deref().unwrap_or("belirsiz"),
            if info.checksums_available {
                "SHA256SUMS doğrulamalı"
            } else {
                "SHA256SUMS yok"
            }
        )
    } else {
        format!(
            "Güncelsiniz ({}): v{} (en güncel: v{})",
            info.github_repo, info.current_version, info.latest_version
        )
    };

    let mut block = widget::column::with_capacity(3)
        .push(widget::text::body(status_line))
        .spacing(sp.space_xxs);

    if let Some(notes) = &info.release_notes
        && !notes.trim().is_empty()
    {
        let preview: String = notes.trim().chars().take(240).collect();
        block = block.push(widget::text::caption(format!("Sürüm notları: {preview}")));
    }

    let mut action_row = widget::row::with_capacity(3)
        .spacing(sp.space_xs)
        .align_y(Alignment::Center);
    if info.update_available {
        if info.flatpak_sandbox {
            action_row = action_row.push(widget::text::caption(
                "Flatpak sandbox algılandı — COSMIC Store veya `flatpak update io.github.cosmodroid.CosmoDroid` ile güncelleyin.",
            ));
        } else {
            action_row = action_row.push(
                widget::button::suggested(if applying {
                    "Güncelleniyor..."
                } else {
                    "Güncelle ve Atomik Uygula"
                })
                .on_press(Message::ApplySelfUpdate),
            );
        }
    }
    if let Some(url) = &info.html_url {
        action_row = action_row.push(
            widget::button::standard("GitHub Sürüm Sayfası")
                .on_press(Message::OpenUrl(url.clone())),
        );
    }
    block.push(action_row).into()
}

fn release_tools_card(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let btn_row = widget::row::with_capacity(5)
        .push(
            widget::button::suggested("Kurulum Sihirbazı").on_press(Message::ToggleContextPage(
                crate::state::ContextPage::OnboardingWizard,
            )),
        )
        .push(widget::button::standard("Kullanıcı Kurulumu").on_press(Message::ApplyUserSetup))
        .push(widget::button::standard("Tanı Paketi (.zip)").on_press(Message::ExportSupportBundle))
        .push(widget::button::standard("Yedek Al (.zip)").on_press(Message::ExportAppBackup))
        .push(
            widget::button::standard(if state.updater.bench_running {
                "Kıyaslanıyor..."
            } else {
                "Kıyaslama (Bench)"
            })
            .on_press(Message::RunHostBenchmark),
        )
        .spacing(sp.space_xs)
        .align_y(Alignment::Center);

    let mut col = widget::column::with_capacity(4)
        .push(widget::text::title4(
            "Sistem Kurulumu, Yedekleme & Hata Raporu",
        ))
        .push(widget::text::caption(
            "Tanı paketi ve yedekler Google Play oturum/token dosyalarını asla dahil etmez; ev dizini yollarını ve e-posta adreslerini maskeler.",
        ))
        .push(btn_row)
        .spacing(sp.space_xs);

    if let Some(md) = &state.updater.bench_markdown {
        col = col.push(widget::text::caption(md));
    }

    cosmic_card(col)
}

fn cosmic_theme_card(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let theme_text = if state.host_report.cosmic_detected {
        "COSMIC masaüstü ortamı algılandı. Karanlık/aydınlık mod, vurgu rengi, köşe yarıçapı ve buzlu cam yüzeyleri libcosmic üzerinden anlık senkronize edilir."
    } else {
        "COSMIC oturumu dışı ortam algılandı. Uygulama bağımsız COSMIC temasını otomatik olarak kullanır."
    };
    cosmic_card(
        widget::column::with_capacity(2)
            .push(widget::text::title4("COSMIC Tema Senkronizasyonu"))
            .push(widget::text::body(theme_text))
            .spacing(sp.space_xxs),
    )
}

fn engine_and_instances_card(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let header =
        widget::row::with_capacity(5)
            .push(widget::text::title4(
                "Android Motoru & Örnek Yönetimi (Gelişmiş)",
            ))
            .push(h_spacer())
            .push(
                widget::button::standard("Android Masaüstünü Aç (Gelişmiş)")
                    .on_press(Message::OpenRawAndroidDesktop),
            )
            .push(widget::button::standard("Çoklu Örnek / Sync").on_press(
                Message::ToggleContextPage(crate::state::ContextPage::MultiInstanceManager),
            ))
            .push(
                widget::button::suggested("+ Yeni Örnek").on_press(Message::ToggleContextPage(
                    crate::state::ContextPage::CreateInstance,
                )),
            )
            .spacing(sp.space_xs)
            .align_y(Alignment::Center);

    let mut col = widget::column::with_capacity(state.instances.len() + 3)
        .push(header)
        .push(widget::text::caption(
            "Normal kullanımda Android motoru arka planda sessizce yönetilir; buradan VM örneklerini manuel başlatabilir, klonlayabilir veya ham Android masaüstünü açabilirsin.",
        ))
        .spacing(sp.space_xs);

    if state.instances.is_empty() {
        col = col.push(widget::text::caption(
            "Henüz oluşturulmuş örnek yok — bir uygulama açtığında veya imaj indirildiğinde otomatik oluşturulur.",
        ));
    } else {
        for inst in &state.instances {
            let status = state.runtime_state_for(inst.id);
            let is_running = status == "running" || status == "paused" || status == "starting";
            let has_hib = state
                .live_summaries
                .iter()
                .find(|s| s.id == inst.id.to_string())
                .is_some_and(|s| s.has_hibernate_state);
            let action_btn = if is_running {
                widget::button::destructive("Durdur").on_press(Message::StopInstance(inst.id))
            } else {
                widget::button::suggested(if has_hib { "2 sn Uyandır" } else { "Başlat" })
                    .on_press(Message::StartInstance(inst.id))
            };
            let mut row = widget::row::with_capacity(8)
                .push(
                    widget::column::with_capacity(2)
                        .push(widget::text::body(&inst.name))
                        .push(widget::text::caption(format!(
                            "{} • {} • {}x{} • {} vCPU / {} MiB • {status}{}",
                            inst.device_profile.display_name,
                            inst.hypervisor.as_str(),
                            inst.display.width,
                            inst.display.height,
                            inst.resources.vcpus,
                            inst.resources.memory_mib,
                            if has_hib { " • 2 sn Hazır" } else { "" }
                        )))
                        .spacing(2),
                )
                .push(h_spacer())
                .push(
                    widget::button::standard("Ekran")
                        .on_press(Message::OpenInstanceViewport(inst.id)),
                );
            if status == "running" {
                row = row.push(
                    widget::button::standard("Uyku (2 sn)")
                        .on_press(Message::HibernateActiveEngine),
                );
            } else if has_hib {
                row = row.push(
                    widget::button::standard("Uyku Sil")
                        .on_press(Message::ClearHibernateState(inst.id)),
                );
            }
            row = row
                .push(widget::button::standard("Klonla").on_press(Message::CloneInstance(inst.id)))
                .push(widget::button::standard("Sıfırla").on_press(Message::ResetInstance(inst.id)))
                .push(action_btn)
                .spacing(sp.space_xs)
                .align_y(Alignment::Center);
            col = col.push(row);
        }
    }

    cosmic_card(col)
}

fn global_preferences_section(state: &UiState) -> Element<'_, Message> {
    widget::settings::section()
        .title("Genel Tercihler (config.ron)")
        .add(
            widget::settings::item::builder(
                "Açılışta Android motorunu arka planda otomatik hazırla (Auto-Warm)",
            )
            .control(
                widget::toggler(state.global_config.auto_start_engine_on_launch)
                    .on_toggle(Message::SetAutoStartEngineOnLaunch),
            ),
        )
        .add(
            widget::settings::item::builder(
                "2 saniyede Anında Açılış (VM RAM durum kaydı / Instant Resume)",
            )
            .control(
                widget::toggler(state.global_config.enable_instant_resume)
                    .on_toggle(Message::SetEnableInstantResume),
            ),
        )
        .add(
            widget::settings::item::builder(
                "Pencere kapanınca motoru arka planda Eco-Uyku'da (0% CPU) tut",
            )
            .control(
                widget::toggler(state.global_config.background_eco_sleep_on_close)
                    .on_toggle(Message::SetBackgroundEcoSleepOnClose),
            ),
        )
        .add(
            widget::settings::item::builder(
                "Android bildirimlerini COSMIC Masaüstü Bildirim Merkezine aktar",
            )
            .control(
                widget::toggler(state.global_config.forward_android_notifications)
                    .on_toggle(Message::SetForwardAndroidNotifications),
            ),
        )
        .add(
            widget::settings::item::builder(
                "COSMIC üst panel Sistem Tepsisi (StatusNotifierItem) simgesi",
            )
            .control(
                widget::toggler(state.global_config.enable_system_tray)
                    .on_toggle(Message::SetEnableSystemTray),
            ),
        )
        .add(
            widget::settings::item::builder(
                "Android masaüstünü gizle (uygulama kapanınca Uygulamalarım'a dön)",
            )
            .control(
                widget::toggler(state.global_config.hide_android_desktop)
                    .on_toggle(Message::SetHideAndroidDesktop),
            ),
        )
        .add(
            widget::settings::item::builder("Gelişmiş: GRUB / ham Android açılış ekranını gizleme")
                .control(
                    widget::toggler(state.global_config.show_raw_boot_screen)
                        .on_toggle(Message::SetShowRawBootScreen),
                ),
        )
        .add(
            widget::settings::item::builder("İlk açılışta Android imajını otomatik indir").control(
                widget::toggler(state.global_config.auto_download_image_on_first_launch)
                    .on_toggle(Message::SetAutoDownloadImage),
            ),
        )
        .add(
            widget::settings::item::builder("Uygulama kurulduğunda COSMIC .desktop kısayolu ekle")
                .control(
                    widget::toggler(state.global_config.create_desktop_shortcuts_on_install)
                        .on_toggle(Message::SetCreateDesktopShortcuts),
                ),
        )
        .add(
            widget::settings::item::builder("Arka planda Eco-Mode (FPS sınırla / VM duraklat)")
                .control(
                    widget::toggler(state.global_config.enable_eco_mode_when_unfocused)
                        .on_toggle(Message::SetEcoMode),
                ),
        )
        .into()
}

fn installed_images_and_channel_card(state: &UiState) -> Element<'_, Message> {
    use cosmodroid_core::ImageChannel;

    let sp = cosmic::theme::spacing();
    let active_ch = state.global_config.image_channel;
    let channel_row = widget::row::with_capacity(5)
        .push(widget::text::caption("Güncelleme Kanalı:"))
        .push(channel_btn(
            "Stable",
            active_ch == ImageChannel::Stable,
            ImageChannel::Stable,
        ))
        .push(channel_btn(
            "Beta",
            active_ch == ImageChannel::Beta,
            ImageChannel::Beta,
        ))
        .push(channel_btn(
            "Nightly",
            active_ch == ImageChannel::Nightly,
            ImageChannel::Nightly,
        ))
        .push(h_spacer())
        .push(
            widget::button::standard("Kullanılmayanları Temizle")
                .on_press(Message::PruneUnusedImages),
        )
        .spacing(sp.space_xs)
        .align_y(Alignment::Center);

    let mut col = widget::column::with_capacity(state.installed_images.len() + 4)
        .push(widget::text::title4(
            "Yüklü Android EROFS İmajları & Kanal Yönetimi",
        ))
        .push(channel_row)
        .spacing(sp.space_xs);

    if state.installed_images.is_empty() {
        col = col.push(widget::text::body(
            "Henüz kurulu Android imajı yok. Kütüphane sekmesinden tek tıkla indirebilir veya çevrimdışı EROFS paketi içe aktarabilirsiniz.",
        ));
    } else {
        for img in &state.installed_images {
            let verify_id = img.id.clone();
            let remove_id = img.id.clone();
            col = col.push(
                widget::row::with_capacity(4)
                    .push(widget::text::body(format!(
                        "{} • Android {} (API {}) • v{} • {} • {} MiB",
                        img.id,
                        img.android_version,
                        img.android_api_level,
                        img.release_version,
                        img.channel.as_str(),
                        img.total_disk_bytes() / (1024 * 1024)
                    )))
                    .push(h_spacer())
                    .push(
                        widget::button::standard("Doğrula")
                            .on_press(Message::VerifyInstalledImage(verify_id)),
                    )
                    .push(
                        widget::button::destructive("Sil")
                            .on_press(Message::RemoveInstalledImage(remove_id)),
                    )
                    .spacing(sp.space_xs)
                    .align_y(Alignment::Center),
            );
        }
    }

    cosmic_card(col)
}

fn channel_btn(
    label: &str,
    selected: bool,
    channel: cosmodroid_core::ImageChannel,
) -> Element<'_, Message> {
    if selected {
        widget::button::suggested(label)
            .on_press(Message::SetImageChannel(channel))
            .into()
    } else {
        widget::button::standard(label)
            .on_press(Message::SetImageChannel(channel))
            .into()
    }
}

fn modular_overlays_card(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let mut col = widget::column::with_capacity(state.installed_overlays.len() + 5)
        .push(widget::text::title4(
            "Modüler EROFS Eklentileri (microG & İsteğe Bağlı Çeviriciler)",
        ))
        .push(widget::text::caption(
            "Salt-okunur overlay katmanları ana GPL-3.0 Android imajını değiştirmeden VM açılışında takılır.",
        ))
        .spacing(sp.space_xs);

    if state.installed_overlays.is_empty() {
        col = col.push(widget::text::body(
            "Yüklü overlay yok. Açık kaynak microG veya kendi sağladığınız ARM çevirici .erofs/.zst paketini aşağıdan ekleyebilirsiniz.",
        ));
    } else {
        for ov in &state.installed_overlays {
            let id_toggle = ov.id.clone();
            let id_remove = ov.id.clone();
            let api_label = match (ov.min_api, ov.max_api) {
                (Some(lo), Some(hi)) => format!("API {lo}..{hi}"),
                (Some(lo), None) => format!("API >={lo}"),
                (None, Some(hi)) => format!("API <={hi}"),
                (None, None) => "Tüm API".into(),
            };
            col = col.push(
                widget::row::with_capacity(4)
                    .push(widget::text::body(format!(
                        "{} ({}) • {} • v{} • {api_label} • {} KiB",
                        ov.name,
                        ov.id,
                        ov.kind,
                        ov.version,
                        ov.size_bytes / 1024
                    )))
                    .push(h_spacer())
                    .push(
                        widget::toggler(ov.enabled)
                            .on_toggle(move |v| Message::ToggleOverlay(id_toggle.clone(), v)),
                    )
                    .push(
                        widget::button::destructive("Kaldır")
                            .on_press(Message::RemoveOverlay(id_remove)),
                    )
                    .spacing(sp.space_s)
                    .align_y(Alignment::Center),
            );
        }
    }

    let kind_row = widget::row::with_capacity(3)
        .push(kind_btn(
            "microG (Açık Kaynak)",
            state.overlay_kind_index == 0,
            0,
        ))
        .push(kind_btn("ARM Çevirici", state.overlay_kind_index == 1, 1))
        .push(kind_btn(
            "Google Services",
            state.overlay_kind_index == 2,
            2,
        ))
        .spacing(sp.space_xs);

    let add_row = widget::row::with_capacity(3)
        .push(
            widget::text_input("Overlay ID (örn. microg-0.3.6)", &state.overlay_id_draft)
                .on_input(Message::OverlayIdChanged)
                .width(Length::FillPortion(2)),
        )
        .push(
            widget::text_input(
                "Yerel .erofs/.zst yolu veya HTTP(S) URL...",
                &state.overlay_source_draft,
            )
            .on_input(Message::OverlaySourceChanged)
            .width(Length::FillPortion(4)),
        )
        .push(widget::button::suggested("Overlay Ekle").on_press(Message::SubmitInstallOverlay))
        .spacing(sp.space_s)
        .align_y(Alignment::Center);

    col = col.push(kind_row).push(add_row);
    cosmic_card(col)
}

fn kind_btn(label: &str, selected: bool, idx: usize) -> Element<'_, Message> {
    if selected {
        widget::button::suggested(label)
            .on_press(Message::OverlayKindSelected(idx))
            .into()
    } else {
        widget::button::standard(label)
            .on_press(Message::OverlayKindSelected(idx))
            .into()
    }
}

fn play_store_auth_card(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let status_line = if state.play_auth.authenticated {
        let mode = if state.play_auth.is_anonymous {
            "Anonim Dispenser"
        } else {
            "Kişisel Oturum"
        };
        format!(
            "Durum: Bağlı ({mode}) — {} • Bölge: {}/{}",
            state.play_auth.email.as_deref().unwrap_or("bilinmiyor"),
            state.global_config.store_locale,
            state.global_config.store_country
        )
    } else {
        format!(
            "Durum: Oturum Yok (F-Droid ve Play Store arama oturumsuz çalışır; Play APK indirme için oturum gerekir) • Bölge: {}/{}",
            state.global_config.store_locale, state.global_config.store_country
        )
    };

    let controls = widget::row::with_capacity(3)
        .push(
            widget::text_input(
                "Anonim token dispenser URL (örn. https://auroraoss.com/api/auth)",
                &state.dispenser_url_draft,
            )
            .on_input(Message::DispenserUrlChanged)
            .width(Length::Fill),
        )
        .push(
            widget::button::suggested("Anonim Giriş").on_press(Message::AuthenticatePlayAnonymous),
        )
        .push(widget::button::standard("Çıkış Yap").on_press(Message::LogoutPlay))
        .spacing(sp.space_s)
        .align_y(Alignment::Center);

    cosmic_card(
        widget::column::with_capacity(3)
            .push(widget::text::title4("Google Play Oturumu & Mağaza Bölgesi"))
            .push(widget::text::body(status_line))
            .push(controls)
            .spacing(sp.space_xs),
    )
}

fn doctor_report_card(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let readiness_label = match state.host_report.readiness {
        ReadinessLevel::Ready => "HAZIR — Donanım hızlandırma tam destekleniyor",
        ReadinessLevel::ReadyWithWarnings => "UYARILARLA HAZIR — Aşağıdaki önerileri inceleyin",
        ReadinessLevel::Blocked => "ENGELLİ — VM başlatmadan önce [FAIL] maddelerini çözün",
    };

    let mut doctor_col = widget::column::with_capacity(state.host_report.checks.len() + 3)
        .push(widget::text::title4("Donanım & Sanallaştırma Raporu"))
        .push(widget::text::body(format!(
            "Durum: {readiness_label} • Önerilen: {:?} + {} • {} vCPU / {} MiB",
            state.host_report.recommended_hypervisor,
            state.host_report.recommended_gpu_backend.label(),
            state.host_report.recommended_vcpus,
            state.host_report.recommended_memory_mib
        )))
        .spacing(sp.space_xs);

    for check in &state.host_report.checks {
        let mut line = widget::column::with_capacity(2)
            .push(widget::text::body(format!(
                "{} [{}] {}: {}",
                check.status.badge(),
                check.category,
                check.title,
                check.summary
            )))
            .spacing(2);

        if let Some(fix) = &check.remediation {
            line = line.push(widget::text::caption(format!("   Çözüm: {fix}")));
        }
        doctor_col = doctor_col.push(line);
    }

    cosmic_card(doctor_col)
}
