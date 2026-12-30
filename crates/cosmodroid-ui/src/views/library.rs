//! App-First COSMIC Library (`Uygulamalarım`) view:
//! real extracted APK icons, recent apps shelf, `Ctrl+K` quick launcher, playtime badges,
//! live self-update banner, and first-launch Android image setup (zero raw VM clutter).

use cosmic::Element;
use cosmic::iced::{Alignment, Length};
use cosmic::widget;
use cosmodroid_proto::InstalledAppInfo;

use crate::app::Message;
use crate::state::{DaemonConnectionState, UiState};
use crate::views::{app_icon_widget, cosmic_card, format_playtime, h_spacer};

/// Stable widget ID for the `Ctrl+K` Library quick-search bar.
pub fn library_search_id() -> widget::Id {
    widget::Id::new("cosmodroid-library-search")
}

pub fn view(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let mut col = widget::column::with_capacity(7).spacing(sp.space_m);

    col = col.push(top_launcher_header(state));

    if let Some(banner) = self_update_banner(state) {
        col = col.push(banner);
    }

    if state.needs_first_launch_image() {
        col = col.push(first_launch_image_card(state));
    }

    if let Some(engine_bar) = subtle_engine_status_bar(state) {
        col = col.push(engine_bar);
    }

    if state.library_query.trim().is_empty() {
        let recent = state.recent_installed_apps();
        if !recent.is_empty() {
            col = col.push(recent_apps_shelf(state, &recent));
        }
    }

    col = col.push(installed_apps_grid(state));

    widget::scrollable(
        widget::container(col)
            .padding(sp.space_l)
            .width(Length::Fill),
    )
    .height(Length::Fill)
    .into()
}

fn top_launcher_header(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let search = widget::text_input(
        "Uygulama ara ve Enter ile aç... (Ctrl+K)",
        &state.library_query,
    )
    .id(library_search_id())
    .on_input(Message::LibraryQueryChanged)
    .on_submit(|_| Message::SubmitLibraryQuickLaunch)
    .width(Length::FillPortion(2));

    widget::row::with_capacity(5)
        .push(widget::text::title2("Uygulamalarım"))
        .push(widget::space().width(Length::Fixed(12.0)))
        .push(search)
        .push(
            widget::button::standard(if state.loading_guest_apps {
                "Yenileniyor..."
            } else {
                "Yenile"
            })
            .on_press(Message::RefreshGuestApps),
        )
        .push(widget::button::suggested("Mağaza'dan Ekle").on_press(Message::JumpToStore))
        .spacing(sp.space_xs)
        .align_y(Alignment::Center)
        .into()
}

fn subtle_engine_status_bar(state: &UiState) -> Option<Element<'_, Message>> {
    let sp = cosmic::theme::spacing();
    if let Some(old_ver) = state.stale_daemon_version() {
        let notice = widget::row::with_capacity(3)
            .push(widget::text::body(format!(
                "Arka planda eski cosmodroid-daemon (v{old_ver}) çalışıyor (uygulama v{}). Motoru yenilemek için yeniden başlatın.",
                cosmodroid_core::APP_VERSION
            )))
            .push(h_spacer())
            .push(
                widget::button::suggested("Motoru Yenile").on_press(Message::RestartDaemon),
            )
            .align_y(Alignment::Center)
            .spacing(sp.space_s);
        return Some(cosmic_card(notice));
    }

    if let DaemonConnectionState::Offline(reason) = &state.daemon {
        let notice = widget::row::with_capacity(4)
            .push(widget::text::body(format!(
                "Arka plan motoru bağlı değil ({reason})."
            )))
            .push(h_spacer())
            .push(widget::button::suggested("Motoru Başlat").on_press(Message::RestartDaemon))
            .push(widget::button::standard("Tekrar Dene").on_press(Message::RefreshDaemon))
            .align_y(Alignment::Center)
            .spacing(sp.space_s);
        return Some(cosmic_card(notice));
    }

    if state.needs_first_launch_image() {
        return None;
    }

    let rt = state.active_runtime_state();
    if rt == "paused" {
        let wake_btn = if let Some(id) = state.viewport.active_instance_id {
            widget::button::suggested("Şimdi Uyandır (<1 sn)").on_press(Message::ResumeInstance(id))
        } else {
            widget::button::suggested("Şimdi Uyandır").on_press(Message::WarmDefaultEngine)
        };
        let bar = widget::row::with_capacity(3)
            .push(widget::text::caption(
                "Android motoru Eco-Uyku modunda (0% CPU, 0 FPS) — herhangi bir uygulamaya tıkladığında <1 saniyede uyanır.",
            ))
            .push(h_spacer())
            .push(wake_btn)
            .align_y(Alignment::Center)
            .spacing(sp.space_s);
        return Some(cosmic_card(bar));
    }

    if rt == "stopped" {
        let (caption, btn_label) = if state.active_has_hibernate_state() {
            (
                "Anında Açılış (2 sn) uyku durumu hazır — bir uygulamaya tıkladığında boot beklemeden doğrudan uyanır.",
                "2 sn'de Uyandır",
            )
        } else {
            (
                "Android motoru beklemede. Herhangi bir uygulamaya tıkladığında otomatik uyanır.",
                "Motoru Arka Planda Hazırla",
            )
        };
        let bar = widget::row::with_capacity(3)
            .push(widget::text::caption(caption))
            .push(h_spacer())
            .push(widget::button::standard(btn_label).on_press(Message::WarmDefaultEngine))
            .align_y(Alignment::Center)
            .spacing(sp.space_s);
        return Some(cosmic_card(bar));
    }

    if (rt == "starting" || rt == "running") && !state.active_boot_completed() {
        let elapsed = state
            .viewport
            .boot_started_at
            .map_or(0, |t| t.elapsed().as_secs());
        let label = if elapsed > 0 {
            format!(
                "Android motoru arka planda hazırlanıyor ({elapsed} sn) — hazır olduğunda uygulamaların otomatik listelenecek."
            )
        } else {
            "Android motoru arka planda hazırlanıyor — hazır olduğunda uygulamaların otomatik listelenecek."
                .to_string()
        };
        let bar = widget::row::with_capacity(3)
            .push(widget::text::caption(label))
            .push(h_spacer())
            .push(widget::button::text("Durumu Gör").on_press(Message::RevealEngineViewport))
            .align_y(Alignment::Center)
            .spacing(sp.space_s);
        return Some(cosmic_card(bar));
    }

    None
}

fn recent_apps_shelf<'a>(
    state: &'a UiState,
    recent: &[&'a InstalledAppInfo],
) -> Element<'a, Message> {
    let sp = cosmic::theme::spacing();
    let mut row = widget::row::with_capacity(4).spacing(sp.space_s);
    for app in recent.iter().take(4) {
        row = row.push(
            widget::container(app_launcher_tile(state, app, true)).width(Length::FillPortion(1)),
        );
    }
    for _ in recent.len().min(4)..4 {
        row = row.push(widget::space().width(Length::FillPortion(1)));
    }

    widget::column::with_capacity(2)
        .push(widget::text::title4("Son Oynananlar"))
        .push(row)
        .spacing(sp.space_xs)
        .into()
}

fn installed_apps_grid(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let filtered = state.filtered_installed_apps();

    let heading = if state.library_query.trim().is_empty() {
        format!("Yüklü Uygulamalar ({})", filtered.len())
    } else {
        format!(
            "Arama Sonuçları: '{}' ({})",
            state.library_query.trim(),
            filtered.len()
        )
    };

    let mut section = widget::column::with_capacity(filtered.len() / 4 + 3)
        .push(widget::text::title4(heading))
        .spacing(sp.space_s);

    if filtered.is_empty() {
        return section.push(empty_library_card(state)).into();
    }

    for chunk in filtered.chunks(4) {
        let mut grid_row = widget::row::with_capacity(4).spacing(sp.space_s);
        for app in chunk {
            grid_row = grid_row.push(
                widget::container(app_launcher_tile(state, app, false))
                    .width(Length::FillPortion(1)),
            );
        }
        for _ in chunk.len()..4 {
            grid_row = grid_row.push(widget::space().width(Length::FillPortion(1)));
        }
        section = section.push(grid_row);
    }

    section.into()
}

fn app_launcher_tile<'a>(
    state: &'a UiState,
    app: &'a InstalledAppInfo,
    highlight: bool,
) -> Element<'a, Message> {
    let sp = cosmic::theme::spacing();
    let cached_path = state
        .store_icon_paths
        .get(&app.package_name)
        .map(AsRef::as_ref);
    let icon = app_icon_widget(
        &app.label,
        &app.package_name,
        app.icon_png.as_deref(),
        cached_path,
        52.0,
    );
    let playtime_secs = state
        .global_config
        .app_playtime_secs
        .get(&app.package_name)
        .copied()
        .unwrap_or(0);
    let badge = format_playtime(playtime_secs);

    let launch_btn = if highlight {
        widget::button::suggested("Oyna / Aç")
    } else {
        widget::button::standard("Aç")
    }
    .on_press(Message::LaunchGuestApp(app.package_name.clone()));

    let header = widget::row::with_capacity(2)
        .push(icon)
        .push(
            widget::column::with_capacity(2)
                .push(widget::text::title4(&app.label))
                .push(widget::text::caption(format!("Süre: {badge}")))
                .spacing(2),
        )
        .spacing(sp.space_s)
        .align_y(Alignment::Center);

    let footer = widget::row::with_capacity(2)
        .push(widget::text::caption(compact_pkg_label(&app.package_name)))
        .push(h_spacer())
        .push(launch_btn)
        .align_y(Alignment::Center);

    cosmic_card(
        widget::column::with_capacity(2)
            .push(header)
            .push(footer)
            .spacing(sp.space_xs),
    )
}

fn empty_library_card(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    if !state.library_query.trim().is_empty() {
        return cosmic_card(
            widget::row::with_capacity(3)
                .push(widget::text::body(format!(
                    "'{}' ile eşleşen yüklü uygulama bulunamadı.",
                    state.library_query.trim()
                )))
                .push(h_spacer())
                .push(
                    widget::button::standard("Aramayı Temizle")
                        .on_press(Message::LibraryQueryChanged(String::new())),
                )
                .align_y(Alignment::Center),
        );
    }

    let starter_chips = widget::row::with_capacity(5)
        .push(
            widget::button::suggested("Aurora Store Kur").on_press(Message::RequestInstallApp {
                package_name: "com.aurora.store".into(),
                source: "fdroid".into(),
            }),
        )
        .push(
            widget::button::standard("F-Droid Kur").on_press(Message::RequestInstallApp {
                package_name: "org.fdroid.fdroid".into(),
                source: "fdroid".into(),
            }),
        )
        .push(
            widget::button::standard("VLC Kur").on_press(Message::RequestInstallApp {
                package_name: "org.videolan.vlc".into(),
                source: "fdroid".into(),
            }),
        )
        .push(widget::button::standard("Mağaza'ya Git").on_press(Message::JumpToStore))
        .spacing(sp.space_xs)
        .align_y(Alignment::Center);

    cosmic_card(
        widget::column::with_capacity(3)
            .push(widget::text::title4("Uygulama Rafın Hazır"))
            .push(widget::text::body(
                "Android arka planda görünmez motor olarak çalışır. Mağaza'dan veya aşağıdaki tek tık kısayollarla uygulama kurduğunda gerçek ikonlarıyla doğrudan buraya düşer.",
            ))
            .push(starter_chips)
            .spacing(sp.space_s),
    )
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
    let mut inner = widget::column::with_capacity(5)
        .push(widget::text::title3("İlk Kurulum: Android Sistem Motoru"))
        .push(widget::text::body(
            "CosmoDroid hafif kalır ve sistem imajını paketine gömmez. Tek tıkla SHA-256 doğrulamalı Bliss OS 16 (Android 13 x86_64 + microG) motorunu indir veya mevcut bir .iso / EROFS paketi seç.",
        ))
        .spacing(sp.space_s);

    if let Some(prog) = &state.download_progress {
        inner = inner
            .push(widget::text::body(format!(
                "{} — %{} ({})",
                prog.artifact, prog.percent, prog.status_text
            )))
            .push(cosmic::iced::widget::progress_bar(
                0.0..=100.0,
                f32::from(prog.percent),
            ));
    } else {
        inner = inner.push(
            widget::row::with_capacity(2)
                .push(
                    widget::button::suggested("Bliss OS 16 Motorunu İndir (Tek Tık)")
                        .on_press(Message::DownloadDefaultImage),
                )
                .push(widget::text::caption("KVM + VirtIO-GPU • ~1.2 GiB"))
                .spacing(sp.space_m)
                .align_y(Alignment::Center),
        );
    }

    let offline_row = widget::row::with_capacity(2)
        .push(
            widget::text_input(
                "Veya doğrudan .iso bağlantısı (https://...) / yerel .iso dosya yolu yapıştır...",
                &state.offline_bundle_path_draft,
            )
            .on_input(Message::OfflineBundlePathChanged)
            .on_submit(|_| Message::SubmitImportOfflineImage)
            .width(Length::Fill),
        )
        .push(
            widget::button::standard("İndir / İçe Aktar")
                .on_press(Message::SubmitImportOfflineImage),
        )
        .spacing(sp.space_xs)
        .align_y(Alignment::Center);

    inner = inner.push(offline_row);
    cosmic_card(inner)
}

fn compact_pkg_label(pkg: &str) -> String {
    let mut out: String = pkg.chars().take(26).collect();
    if pkg.chars().count() > 26 {
        out.push('…');
    }
    out
}
