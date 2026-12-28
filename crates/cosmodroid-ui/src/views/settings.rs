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
    col = col.push(global_preferences_section(state));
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

fn global_preferences_section(state: &UiState) -> Element<'_, Message> {
    widget::settings::section()
        .title("Genel Tercihler (config.ron)")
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
