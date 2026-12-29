//! Library view: First-Launch Android `EROFS` download banner + quick-launch VM/App shelf.

use cosmic::Element;
use cosmic::iced::{Alignment, Length};
use cosmic::widget;

use crate::app::Message;
use crate::state::{ContextPage, DaemonConnectionState, UiState};
use crate::views::{cosmic_card, h_spacer};

pub fn view(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let mut col = widget::column::with_capacity(5).spacing(sp.space_m);

    // Header row
    let header = widget::row::with_capacity(3)
        .push(widget::text::title2("Uygulama Kütüphanesi"))
        .push(h_spacer())
        .push(
            widget::button::suggested("Yeni Örnek")
                .on_press(Message::ToggleContextPage(ContextPage::CreateInstance)),
        )
        .align_y(Alignment::Center);
    col = col.push(header);

    // Live GitHub Self-Update / Relaunch banner
    if let Some(banner) = self_update_banner(state) {
        col = col.push(banner);
    }

    // First-launch on-demand Android EROFS image download card
    if state.needs_first_launch_image() {
        col = col.push(first_launch_image_card(state));
    }

    // Daemon connectivity / version mismatch notices
    if let Some(old_ver) = state.stale_daemon_version() {
        let notice = widget::row::with_capacity(3)
            .push(widget::text::body(format!(
                "Arka planda eski cosmodroid-daemon (v{old_ver}) çalışıyor (uygulama v{}). VM başlatmak için daemon'u yeniden başlatın.",
                cosmodroid_core::APP_VERSION
            )))
            .push(h_spacer())
            .push(
                widget::button::suggested("Daemon'u Yeniden Başlat")
                    .on_press(Message::RestartDaemon),
            )
            .align_y(Alignment::Center)
            .spacing(sp.space_s);
        col = col.push(cosmic_card(notice));
    } else if let DaemonConnectionState::Offline(reason) = &state.daemon {
        let notice = widget::row::with_capacity(4)
            .push(widget::text::body(format!(
                "cosmodroid-daemon bağlı değil ({reason}). Örnekleri başlatmak için daemon'u çalıştırın."
            )))
            .push(h_spacer())
            .push(widget::button::suggested("Daemon'u Başlat").on_press(Message::RestartDaemon))
            .push(widget::button::standard("Tekrar Bağlan").on_press(Message::RefreshDaemon))
            .align_y(Alignment::Center)
            .spacing(sp.space_s);
        col = col.push(cosmic_card(notice));
    }

    // Configured instances quick-launch cards
    col = col.push(widget::text::title4("Android Örneklerim"));
    if state.instances.is_empty() {
        let empty = widget::column::with_capacity(2)
            .push(widget::text::body(
                "Henüz yapılandırılmış bir Android örneği yok. Sağ üstteki 'Yeni Örnek' düğmesiyle ilk oyun/uygulama örneğini oluşturabilirsin.",
            ))
            .push(
                widget::button::suggested("İlk Örneği Oluştur")
                    .on_press(Message::ToggleContextPage(ContextPage::CreateInstance)),
            )
            .spacing(sp.space_s);
        col = col.push(cosmic_card(empty));
    } else {
        for inst in &state.instances {
            let status = state.runtime_state_for(inst.id);
            let is_running = status == "running" || status == "paused";
            let action_btn = if is_running {
                widget::button::destructive("Durdur").on_press(Message::StopInstance(inst.id))
            } else {
                widget::button::suggested("Başlat").on_press(Message::StartInstance(inst.id))
            };

            let row = widget::row::with_capacity(4)
                .push(
                    widget::column::with_capacity(2)
                        .push(widget::text::title4(&inst.name))
                        .push(widget::text::caption(format!(
                            "{} • {}x{} @ {}Hz • {} vCPU / {} MiB • durum: {status}",
                            inst.device_profile.display_name,
                            inst.display.width,
                            inst.display.height,
                            inst.display.refresh_rate_hz,
                            inst.resources.vcpus,
                            inst.resources.memory_mib
                        )))
                        .spacing(sp.space_xxs),
                )
                .push(h_spacer())
                .push(
                    widget::button::standard("Ekranı Aç")
                        .on_press(Message::OpenInstanceViewport(inst.id)),
                )
                .push(action_btn)
                .spacing(sp.space_s)
                .align_y(Alignment::Center);

            col = col.push(cosmic_card(row));
        }
    }

    widget::scrollable(
        widget::container(col)
            .padding(sp.space_l)
            .width(Length::Fill),
    )
    .height(Length::Fill)
    .into()
}

fn self_update_banner(state: &UiState) -> Option<Element<'_, Message>> {
    let sp = cosmic::theme::spacing();
    if let Some(ver) = &state.updater.last_applied_version {
        let banner = widget::row::with_capacity(3)
            .push(widget::text::body(format!(
                "CosmoDroid v{ver} yüklendi ve arka plan servisi yenilendi!"
            )))
            .push(h_spacer())
            .push(
                widget::button::suggested(format!("Yeni Sürümü Başlat (v{ver})"))
                    .on_press(Message::RelaunchApp),
            )
            .align_y(Alignment::Center)
            .spacing(sp.space_s);
        return Some(cosmic_card(banner));
    }
    if let Some(check) = &state.updater.latest_check
        && check.update_available
        && !check.flatpak_sandbox
    {
        let banner = widget::row::with_capacity(4)
            .push(widget::text::body(format!(
                "GitHub üzerinde yeni CosmoDroid sürümü hazır: v{} -> v{}",
                check.current_version, check.latest_version
            )))
            .push(h_spacer())
            .push(
                widget::button::suggested(if state.updater.applying {
                    "Güncelleniyor..."
                } else {
                    "Şimdi Güncelle"
                })
                .on_press(Message::ApplySelfUpdate),
            )
            .push(widget::button::standard("Detaylar").on_press(Message::JumpToSettings))
            .align_y(Alignment::Center)
            .spacing(sp.space_xs);
        return Some(cosmic_card(banner));
    }
    None
}

fn first_launch_image_card(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let mut inner = widget::column::with_capacity(4)
        .push(widget::text::title3("İlk Kurulum: Android Sistem İmajı"))
        .push(widget::text::body(
            "CosmoDroid kurulum paketini hafif tutmak için Android imajını ilk açılışta indirir. Açık kaynaklı Bliss OS 16.9.7 FOSS (Android 13 + microG) çoklu ayna, kesintiden devam (Range) ve SHA-256 doğrulama ile indirilir.",
        ))
        .spacing(sp.space_s);

    if let Some(prog) = &state.download_progress {
        inner = inner
            .push(widget::text::caption(format!(
                "{} — {} ({}%)",
                prog.image_id, prog.status_text, prog.percent
            )))
            .push(cosmic::iced::widget::progress_bar(
                0.0..=100.0,
                f32::from(prog.percent),
            ));
    } else {
        inner = inner
            .push(
                widget::row::with_capacity(2)
                    .push(
                        widget::button::suggested(
                            "Android İmajını İndir (Bliss OS 16 FOSS • 2.2 GB)",
                        )
                        .on_press(Message::DownloadDefaultImage),
                    )
                    .push(
                        widget::button::standard("Sistem Gereksinimlerini Gör")
                            .on_press(Message::JumpToSettings),
                    )
                    .spacing(sp.space_s),
            )
            .push(
                widget::row::with_capacity(2)
                    .push(
                        widget::text_input(
                            "Veya .iso URL'si / yerel .iso dosyası / EROFS klasör yolu...",
                            &state.offline_bundle_path_draft,
                        )
                        .on_input(Message::OfflineBundlePathChanged)
                        .on_submit(|_| Message::SubmitImportOfflineImage)
                        .width(Length::Fill),
                    )
                    .push(
                        widget::button::standard("URL'den İndir / İçe Aktar")
                            .on_press(Message::SubmitImportOfflineImage),
                    )
                    .spacing(sp.space_s)
                    .align_y(Alignment::Center),
            );
    }

    cosmic_card(inner)
}
