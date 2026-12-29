//! Phase 8 COSMIC Onboarding Wizard context drawer:
//! guides new users through KVM/udev host setup, GPU & hypervisor auto-selection,
//! first Android `EROFS` image pull (or offline bundle import), and GitHub Releases auto-update setup.

use cosmic::Element;
use cosmic::iced::{Alignment, Length};
use cosmic::widget;

use crate::app::Message;
use crate::state::UiState;
use crate::views::{cosmic_card, h_spacer};

const TOTAL_STEPS: u8 = 4;

pub fn drawer_view(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let step = state.updater.onboarding_step.min(TOTAL_STEPS - 1);

    let step_bar = widget::row::with_capacity(4)
        .push(step_chip("1. KVM", step == 0, 0))
        .push(step_chip("2. GPU", step == 1, 1))
        .push(step_chip("3. İmaj", step == 2, 2))
        .push(step_chip("4. GitHub", step == 3, 3))
        .spacing(sp.space_xxs);

    let body = match step {
        0 => step_kvm_setup(state),
        1 => step_gpu_hypervisor(state),
        2 => step_android_image(state),
        _ => step_github_and_finish(state),
    };

    let nav_row = build_nav_row(step);

    let content = widget::column::with_capacity(4)
        .push(widget::text::caption(format!(
            "CosmoDroid v{} Kurulum Sihirbazı — Adım {}/{TOTAL_STEPS}",
            cosmodroid_core::APP_VERSION,
            step + 1
        )))
        .push(step_bar)
        .push(body)
        .push(nav_row)
        .spacing(sp.space_m);

    widget::scrollable(
        widget::container(content)
            .padding(sp.space_s)
            .width(Length::Fill),
    )
    .height(Length::Fill)
    .into()
}

fn step_chip(label: &str, active: bool, idx: u8) -> Element<'_, Message> {
    if active {
        widget::button::suggested(label)
            .on_press(Message::OnboardingStepSelected(idx))
            .into()
    } else {
        widget::button::standard(label)
            .on_press(Message::OnboardingStepSelected(idx))
            .into()
    }
}

fn step_kvm_setup(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let st = &state.updater.setup_status;
    let kvm_line = if st.kvm_accessible {
        "[OK] /dev/kvm erişilebilir (donanım sanallaştırma hazır)"
    } else if st.kvm_present {
        "[UYARI] /dev/kvm mevcut ancak kullanıcı izni eksik — aşağıdaki sudo komutunu çalıştırın"
    } else {
        "[HATA] /dev/kvm bulunamadı — BIOS/UEFI içinden Intel VT-x / AMD-V açılmalı"
    };
    let udev_line = if st.udev_rules_installed {
        "[OK] /etc/udev/rules.d/70-cosmodroid.rules kurulu"
    } else {
        "[BİLGİ] udev kuralı henüz sistem genelinde kurulu değil"
    };
    let user_line = format!(
        "Kullanıcı servisi: {} • Masaüstü girdisi: {}",
        if st.user_systemd_service_installed {
            "Kurulu"
        } else {
            "Eksik"
        },
        if st.desktop_launcher_installed {
            "Kurulu"
        } else {
            "Eksik"
        }
    );

    let mut col = widget::column::with_capacity(6)
        .push(widget::text::title4("Adım 1: KVM & Masaüstü Entegrasyonu"))
        .push(widget::text::body(kvm_line))
        .push(widget::text::body(udev_line))
        .push(widget::text::caption(user_line))
        .push(
            widget::row::with_capacity(2)
                .push(
                    widget::button::suggested("Kullanıcı Kurulumunu Uygula")
                        .on_press(Message::ApplyUserSetup),
                )
                .push(widget::button::standard("Sistemi Tara").on_press(Message::RunDoctor))
                .spacing(sp.space_xs),
        )
        .spacing(sp.space_xs);

    if !st.kvm_accessible || !st.udev_rules_installed {
        col = col.push(widget::text::caption(format!(
            "Yönetici (sudo) düzeltme komutu (CLI: `cosmodroid setup --print-privileged-fix`):\n{}",
            state
                .updater
                .privileged_fix_preview
                .lines()
                .take(8)
                .collect::<Vec<_>>()
                .join("\n")
        )));
    }

    cosmic_card(col)
}

fn step_gpu_hypervisor(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let rep = &state.host_report;
    let gpu_summary = if rep.gpus.is_empty() {
        "Özel Vulkan/DRM GPU algılanamadı (yazılım fallback kullanılabilir).".to_string()
    } else {
        rep.gpus
            .iter()
            .map(|g| {
                format!(
                    "{} ({}, sürücü: {})",
                    g.card_name,
                    g.vendor.label(),
                    g.driver.as_deref().unwrap_or("bilinmiyor")
                )
            })
            .collect::<Vec<_>>()
            .join(" • ")
    };

    let mut col = widget::column::with_capacity(6)
        .push(widget::text::title4("Adım 2: GPU & Hypervisor Önerisi"))
        .push(widget::text::body(format!("Algılanan GPU: {gpu_summary}")))
        .push(widget::text::body(format!(
            "Önerilen motor: {:?} + {} • {} vCPU / {} MiB RAM",
            rep.recommended_hypervisor,
            rep.recommended_gpu_backend.label(),
            rep.recommended_vcpus,
            rep.recommended_memory_mib
        )))
        .push(widget::text::caption(format!(
            "crosvm: {} • gfxstream: {} • Toplam RAM: {} MiB",
            if rep.crosvm_available {
                "Hazır"
            } else {
                "Kurulu değil"
            },
            if rep.crosvm_supports_gfxstream {
                "Destekli"
            } else {
                "Yok"
            },
            rep.total_host_ram_mib
        )))
        .push(
            widget::button::standard(if state.updater.bench_running {
                "Kıyaslama Çalışıyor..."
            } else {
                "Hızlı Donanım Kıyaslaması Çalıştır"
            })
            .on_press(Message::RunHostBenchmark),
        )
        .spacing(sp.space_xs);

    if let Some(md) = &state.updater.bench_markdown {
        col = col.push(widget::text::caption(
            md.lines().take(10).collect::<Vec<_>>().join("\n"),
        ));
    }

    cosmic_card(col)
}

fn step_android_image(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let img_status = if state.installed_images.is_empty() {
        "Henüz Android sistem imajı indirilmedi. İlk kurulumda SHA-256 doğrulamalı açık kaynak Bliss OS 16 FOSS (Android 13 + microG) indirebilir veya kendi .iso / EROFS imajınızı içe aktarabilirsiniz.".to_string()
    } else {
        format!(
            "{} adet Android imajı hazır: {}",
            state.installed_images.len(),
            state
                .installed_images
                .iter()
                .map(|m| m.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )
    };

    let mut col = widget::column::with_capacity(5)
        .push(widget::text::title4("Adım 3: İlk Android Sistem İmajı"))
        .push(widget::text::body(img_status))
        .push(
            widget::button::suggested("Bliss OS 16 FOSS (Android 13) İmajını İndir")
                .on_press(Message::DownloadDefaultImage),
        )
        .push(
            widget::row::with_capacity(2)
                .push(
                    widget::text_input(
                        "Yerel .iso dosyası veya EROFS klasörü yolu...",
                        &state.offline_bundle_path_draft,
                    )
                    .on_input(Message::OfflineBundlePathChanged)
                    .width(Length::Fill),
                )
                .push(
                    widget::button::standard("İçe Aktar")
                        .on_press(Message::SubmitImportOfflineImage),
                )
                .spacing(sp.space_xs),
        )
        .spacing(sp.space_xs);

    if let Some(prog) = &state.download_progress {
        col = col.push(widget::text::caption(format!(
            "{} — %{}",
            prog.status_text, prog.percent
        )));
    }

    cosmic_card(col)
}

fn step_github_and_finish(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let col = widget::column::with_capacity(6)
        .push(widget::text::title4("Adım 4: GitHub Otomatik Güncellemeleri"))
        .push(widget::text::body(
            "GitHub deponuzun main dalına her değişiklik yapıldığında yeni sürüm otomatik yayınlanır; CosmoDroid yeni sürümü algılar, SHA-256 doğrulamasıyla indirir ve atomik olarak günceller.",
        ))
        .push(
            widget::row::with_capacity(2)
                .push(
                    widget::text_input(
                        "owner/repo (örn. whateverxxtr/cosmodroid)",
                        &state.updater.github_repo_draft,
                    )
                        .on_input(Message::GithubRepoDraftChanged)
                        .width(Length::Fill),
                )
                .push(widget::button::standard("Kaydet").on_press(Message::SaveGithubRepo))
                .spacing(sp.space_xs),
        )
        .push(
            widget::row::with_capacity(2)
                .push(widget::text::caption(
                    "Açılışta ve arka planda (5 dk) GitHub güncellemelerini denetle",
                ))
                .push(h_spacer())
                .push(
                    widget::toggler(state.global_config.check_app_updates_on_startup)
                        .on_toggle(Message::SetCheckAppUpdatesOnStartup),
                )
                .align_y(Alignment::Center),
        )
        .push(
            widget::button::suggested("Kurulumu Tamamla ve Başla")
                .on_press(Message::CompleteOnboardingWizard),
        )
        .spacing(sp.space_s);

    cosmic_card(col)
}

fn build_nav_row(step: u8) -> Element<'static, Message> {
    let sp = cosmic::theme::spacing();
    let mut row = widget::row::with_capacity(3)
        .spacing(sp.space_xs)
        .align_y(Alignment::Center);

    if step > 0 {
        row = row.push(
            widget::button::standard("Geri").on_press(Message::OnboardingStepSelected(step - 1)),
        );
    }
    row = row.push(h_spacer());
    if step + 1 < TOTAL_STEPS {
        row = row.push(
            widget::button::suggested("İleri").on_press(Message::OnboardingStepSelected(step + 1)),
        );
    } else {
        row = row
            .push(widget::button::suggested("Bitir").on_press(Message::CompleteOnboardingWizard));
    }
    row.into()
}
