//! Store view: Native COSMIC discovery, source/compatibility filters, live progress bar,
//! update checker, local APK/XAPK installer, cached icons, and details drawer trigger.

use cosmic::Element;
use cosmic::iced::{Alignment, Length};
use cosmic::widget;
use cosmodroid_store::{CompatibilityBadge, StoreAppDetails, StoreSource};

use crate::app::Message;
use crate::state::{CompatFilter, StoreSourceFilter, UiState};
use crate::views::{cosmic_card, h_spacer};

pub fn view(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let mut col = widget::column::with_capacity(12).spacing(sp.space_m);

    col = col.push(header_row(state));
    col = col.push(search_and_filter_controls(state));

    if let Some(prog) = &state.install_progress {
        col = col.push(install_progress_card(prog));
    }

    if !state.available_updates.is_empty() {
        col = col.push(updates_card(state));
    }

    col = col.push(local_package_card(state));

    let apps = state.filtered_store_apps();
    if apps.is_empty() {
        col = col.push(cosmic_card(widget::text::body(
            "Aramanız veya filtrelerinizle eşleşen uygulama bulunamadı.",
        )));
    } else {
        for app in apps {
            col = col.push(store_app_card(state, app));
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

fn header_row(state: &UiState) -> Element<'_, Message> {
    let subtitle = if state.store_searching {
        "Google Play ve F-Droid taranıyor..."
    } else if state.store_live_results.is_some() {
        "Canlı Mağaza Sonuçları • Google Play + F-Droid"
    } else {
        "Google Play + F-Droid • Canlı Arama & Tek Tıkla Kurulum"
    };

    widget::row::with_capacity(3)
        .push(widget::text::title2("Uygulama Mağazası"))
        .push(h_spacer())
        .push(widget::text::caption(subtitle))
        .align_y(Alignment::Center)
        .into()
}

fn search_and_filter_controls(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let mut search_row = widget::row::with_capacity(4)
        .push(
            widget::search_input(
                "Play Store veya F-Droid'de uygulama/oyun ara...",
                &state.store_query,
            )
            .on_input(Message::StoreQueryChanged)
            .on_submit(|_| Message::SubmitStoreSearch)
            .width(Length::Fill),
        )
        .push(
            widget::button::suggested(if state.store_searching {
                "Aranıyor..."
            } else {
                "Ara"
            })
            .on_press(Message::SubmitStoreSearch),
        )
        .push(
            widget::button::standard(if state.checking_updates {
                "Denetleniyor..."
            } else {
                "Güncellemeleri Denetle"
            })
            .on_press(Message::CheckUpdates),
        )
        .spacing(sp.space_s)
        .align_y(Alignment::Center);

    if state.store_live_results.is_some() {
        search_row = search_row
            .push(widget::button::standard("Öne Çıkanlar").on_press(Message::ClearStoreSearch));
    }

    let filter_row = widget::row::with_capacity(6)
        .push(filter_btn(
            "Tümü",
            state.store_source_filter == StoreSourceFilter::All,
            Message::SetSourceFilter(StoreSourceFilter::All),
        ))
        .push(filter_btn(
            "Google Play",
            state.store_source_filter == StoreSourceFilter::GooglePlay,
            Message::SetSourceFilter(StoreSourceFilter::GooglePlay),
        ))
        .push(filter_btn(
            "F-Droid",
            state.store_source_filter == StoreSourceFilter::FDroid,
            Message::SetSourceFilter(StoreSourceFilter::FDroid),
        ))
        .push(h_spacer())
        .push(filter_btn(
            "Tüm Uyumluluklar",
            state.store_compat_filter == CompatFilter::All,
            Message::SetCompatFilter(CompatFilter::All),
        ))
        .push(filter_btn(
            "Doğrulandı / Oynanabilir",
            state.store_compat_filter == CompatFilter::PlayableOnly,
            Message::SetCompatFilter(CompatFilter::PlayableOnly),
        ))
        .spacing(sp.space_xs)
        .align_y(Alignment::Center);

    widget::column::with_capacity(2)
        .push(search_row)
        .push(filter_row)
        .spacing(sp.space_xs)
        .into()
}

fn filter_btn(label: &str, active: bool, msg: Message) -> Element<'_, Message> {
    if active {
        widget::button::suggested(label).on_press(msg).into()
    } else {
        widget::button::standard(label).on_press(msg).into()
    }
}

fn install_progress_card(prog: &crate::state::InstallProgressUi) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    cosmic_card(
        widget::column::with_capacity(3)
            .push(widget::text::title4(format!(
                "Kuruluyor: {} (%{} tamamlandı)",
                prog.package_name, prog.percent
            )))
            .push(widget::text::caption(&prog.stage))
            .push(cosmic::iced::widget::progress_bar(
                0.0..=100.0,
                f32::from(prog.percent),
            ))
            .spacing(sp.space_xxs),
    )
}

fn updates_card(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let mut col = widget::column::with_capacity(state.available_updates.len() + 1)
        .push(widget::text::title4(format!(
            "Kullanılabilir Güncellemeler ({})",
            state.available_updates.len()
        )))
        .spacing(sp.space_xs);

    for upd in &state.available_updates {
        col = col.push(
            widget::row::with_capacity(3)
                .push(widget::text::body(format!(
                    "{} ({}) — v{} → v{} [{}]",
                    upd.title,
                    upd.package_name,
                    upd.installed_version_code,
                    upd.available_version_code,
                    upd.available_version_name
                )))
                .push(h_spacer())
                .push(
                    widget::button::suggested("Güncelle").on_press(Message::RequestInstallApp {
                        package_name: upd.package_name.clone(),
                        source: upd.source.clone(),
                    }),
                )
                .align_y(Alignment::Center),
        );
    }
    cosmic_card(col)
}

fn local_package_card(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    cosmic_card(
        widget::row::with_capacity(3)
            .push(
                widget::text_input(
                    "Yerel .apk / .xapk / .apkm / .apks dosya yolu...",
                    &state.local_apk_path_input,
                )
                .on_input(Message::LocalApkInputChanged)
                .on_submit(|_| Message::SubmitLocalApkInstall)
                .width(Length::Fill),
            )
            .push(
                widget::button::standard("Yerel Paket Kur")
                    .on_press(Message::SubmitLocalApkInstall),
            )
            .spacing(sp.space_s)
            .align_y(Alignment::Center),
    )
}

fn store_app_card<'a>(state: &'a UiState, app: &'a StoreAppDetails) -> Element<'a, Message> {
    let sp = cosmic::theme::spacing();
    let source_label = match app.source {
        StoreSource::GooglePlay => "Google Play",
        StoreSource::FDroid => "F-Droid",
        StoreSource::LocalPackage => "Yerel APK",
    };
    let compat_label = match app.compatibility {
        CompatibilityBadge::Verified => "Doğrulandı",
        CompatibilityBadge::Playable => "Oynanabilir",
        CompatibilityBadge::RequiresArmTranslator => "ARM Çevirici Gerekir",
        CompatibilityBadge::BlockedByAntiCheat => "Anti-Cheat Engelli",
        CompatibilityBadge::Unknown => "Bilinmiyor",
    };
    let rating_text = app
        .rating
        .map_or_else(|| "-".to_string(), |r| format!("{r:.1} ★"));
    let is_installing = state.store_installing_pkg.as_deref() == Some(app.package_name.as_str());

    let install_btn = if is_installing {
        widget::button::standard("Kuruluyor...")
    } else {
        widget::button::suggested("Tek Tıkla Kur").on_press(Message::RequestInstallApp {
            package_name: app.package_name.clone(),
            source: app.source.as_code().to_string(),
        })
    };

    let summary_text = if app.summary.is_empty() {
        format!("Paket: {}", app.package_name)
    } else {
        app.summary.clone()
    };

    let mut row = widget::row::with_capacity(5)
        .align_y(Alignment::Center)
        .spacing(sp.space_m);

    if let Some(icon_path) = state.store_icon_paths.get(&app.package_name) {
        row = row.push(
            widget::image(widget::image::Handle::from_path(icon_path))
                .width(Length::Fixed(44.0))
                .height(Length::Fixed(44.0)),
        );
    }

    row = row
        .push(
            widget::column::with_capacity(3)
                .push(widget::text::title4(&app.title))
                .push(widget::text::body(summary_text))
                .push(widget::text::caption(format!(
                    "{} • {} • {} • {} • {}",
                    app.developer, app.package_name, source_label, rating_text, compat_label
                )))
                .spacing(sp.space_xxs),
        )
        .push(h_spacer())
        .push(
            widget::button::standard("Detaylar").on_press(Message::OpenAppDetails {
                package_name: app.package_name.clone(),
                source: app.source.as_code().to_string(),
            }),
        )
        .push(install_btn);

    cosmic_card(row)
}
