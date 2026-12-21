//! Store view: Native COSMIC discovery & one-click install UI (wired for Phase 4 Play Protobuf & F-Droid).

use cosmic::Element;
use cosmic::iced::{Alignment, Length};
use cosmic::widget;
use cosmodroid_store::{CompatibilityBadge, StoreSource};

use crate::app::Message;
use crate::state::UiState;
use crate::views::{cosmic_card, h_spacer};

pub fn view(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let mut col = widget::column::with_capacity(6).spacing(sp.space_m);

    col = col.push(
        widget::row::with_capacity(2)
            .push(widget::text::title2("Uygulama Mağazası"))
            .push(h_spacer())
            .push(widget::text::caption(
                "Play Store Protobuf + F-Droid • Faz 4 canlı bağlanacak",
            ))
            .align_y(Alignment::Center),
    );

    col = col.push(
        widget::search_input(
            "Play Store veya F-Droid'de uygulama/oyun ara...",
            &state.store_query,
        )
        .on_input(Message::StoreQueryChanged)
        .width(Length::Fill),
    );

    let apps = state.filtered_store_apps();
    if apps.is_empty() {
        col = col.push(cosmic_card(widget::text::body(
            "Aramanızla eşleşen uygulama bulunamadı.",
        )));
    } else {
        for app in apps {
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

            let card_row = widget::row::with_capacity(3)
                .push(
                    widget::column::with_capacity(3)
                        .push(widget::text::title4(&app.title))
                        .push(widget::text::body(&app.summary))
                        .push(widget::text::caption(format!(
                            "{} • {} • {} • {} • {}",
                            app.developer,
                            app.package_name,
                            source_label,
                            rating_text,
                            compat_label
                        )))
                        .spacing(sp.space_xxs),
                )
                .push(h_spacer())
                .push(
                    widget::button::suggested("Tek Tıkla Kur")
                        .on_press(Message::RequestInstallApp(app.package_name.clone())),
                )
                .align_y(Alignment::Center)
                .spacing(sp.space_m);

            col = col.push(cosmic_card(card_row));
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
