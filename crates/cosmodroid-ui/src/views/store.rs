//! Store view: Native COSMIC discovery & one-click install UI wired to `Google Play` & `F-Droid`.

use cosmic::Element;
use cosmic::iced::{Alignment, Length};
use cosmic::widget;
use cosmodroid_store::{CompatibilityBadge, StoreAppDetails, StoreSource};

use crate::app::Message;
use crate::state::UiState;
use crate::views::{cosmic_card, h_spacer};

pub fn view(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let mut col = widget::column::with_capacity(8).spacing(sp.space_m);

    let subtitle = if state.store_searching {
        "Google Play ve F-Droid taranıyor..."
    } else if state.store_live_results.is_some() {
        "Canlı Mağaza Sonuçları • Google Play + F-Droid"
    } else {
        "Google Play + F-Droid • Canlı Arama & Tek Tıkla Kurulum"
    };

    col = col.push(
        widget::row::with_capacity(2)
            .push(widget::text::title2("Uygulama Mağazası"))
            .push(h_spacer())
            .push(widget::text::caption(subtitle))
            .align_y(Alignment::Center),
    );

    let mut search_row = widget::row::with_capacity(3)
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
        .spacing(sp.space_s)
        .align_y(Alignment::Center);

    if state.store_live_results.is_some() {
        search_row = search_row
            .push(widget::button::standard("Öne Çıkanlar").on_press(Message::ClearStoreSearch));
    }

    col = col.push(search_row);

    let apps = state.filtered_store_apps();
    if apps.is_empty() {
        col = col.push(cosmic_card(widget::text::body(
            "Aramanızla eşleşen uygulama bulunamadı. Farklı bir anahtar kelime veya paket adı (örn. org.videolan.vlc) deneyin.",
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

    let card_row = widget::row::with_capacity(3)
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
        .push(install_btn)
        .align_y(Alignment::Center)
        .spacing(sp.space_m);

    cosmic_card(card_row)
}
