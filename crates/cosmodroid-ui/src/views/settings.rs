//! Settings & Live System Diagnostics (`cosmodroid-doctor`) view.

use cosmic::Element;
use cosmic::iced::{Alignment, Length};
use cosmic::widget;
use cosmodroid_doctor::ReadinessLevel;

use crate::app::Message;
use crate::state::UiState;
use crate::views::{cosmic_card, h_spacer};

pub fn view(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let mut col = widget::column::with_capacity(6).spacing(sp.space_m);

    col = col.push(
        widget::row::with_capacity(3)
            .push(widget::text::title2("Ayarlar ve Sistem Teşhisi"))
            .push(h_spacer())
            .push(widget::button::standard("Sistemi Yeniden Tara").on_press(Message::RunDoctor))
            .align_y(Alignment::Center),
    );

    // COSMIC theme bridge status card
    let theme_text = if state.host_report.cosmic_detected {
        "COSMIC masaüstü ortamı algılandı. Karanlık/aydınlık mod, vurgu rengi, köşe yarıçapı ve buzlu cam yüzeyleri libcosmic üzerinden anlık senkronize edilir."
    } else {
        "COSMIC oturumu dışı ortam algılandı. Uygulama bağımsız COSMIC temasını otomatik olarak kullanır."
    };
    col = col.push(cosmic_card(
        widget::column::with_capacity(2)
            .push(widget::text::title4("COSMIC Tema Senkronizasyonu"))
            .push(widget::text::body(theme_text))
            .spacing(sp.space_xxs),
    ));

    // Persistent GlobalConfig (.ron) settings section
    let prefs = widget::settings::section()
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
        );
    col = col.push(prefs);

    // Live cosmodroid-doctor summary & checks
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

    col = col.push(cosmic_card(doctor_col));

    widget::scrollable(
        widget::container(col)
            .padding(sp.space_l)
            .width(Length::Fill),
    )
    .height(Length::Fill)
    .into()
}
