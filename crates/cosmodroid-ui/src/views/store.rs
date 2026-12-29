//! BlueStacks-style native COSMIC Store view: top search + inline Login button,
//! Featured Hero Banner, multi-column visual app/game grid with real icons or colorful
//! monogram tiles, Browse By Category chips, Installed Apps tab with 1-click embedded
//! launch, live install progress bar, and local `.apk`/`.xapk` sideloader.

use cosmic::Element;
use cosmic::iced::alignment::{Horizontal, Vertical};
use cosmic::iced::{Alignment, Background, Border, Color, Length};
use cosmic::widget;
use cosmodroid_proto::InstalledAppInfo;
use cosmodroid_store::{CompatibilityBadge, StoreAppDetails, StoreSource};

use crate::app::Message;
use crate::state::{
    CompatFilter, ContextPage, StoreCategory, StoreSourceFilter, StoreTab, UiState,
};
use crate::views::{cosmic_card, h_spacer};

pub fn view(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let mut col = widget::column::with_capacity(10).spacing(sp.space_m);

    col = col.push(top_store_bar(state));

    if let Some(prog) = &state.install_progress {
        col = col.push(install_progress_card(prog));
    }

    if !state.available_updates.is_empty() {
        col = col.push(updates_card(state));
    }

    match state.store_tab {
        StoreTab::Discover => {
            if let Some(hero) = state.active_hero_app() {
                col = col.push(hero_banner_card(state, hero));
            }
            col = col.push(category_and_filter_bar(state));
            col = col.push(store_grid_section(state));
            col = col.push(local_package_card(state));
        }
        StoreTab::Installed => {
            col = col.push(installed_apps_section(state));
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

fn top_store_bar(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();

    let installed_label = if state.installed_guest_apps.is_empty() {
        "Yüklü Uygulamalar".to_string()
    } else {
        format!("Yüklü ({})", state.installed_guest_apps.len())
    };

    let account_btn: Element<'_, Message> = if state.play_auth.authenticated {
        let email = state.play_auth.email.as_deref().unwrap_or("Anonim Play");
        widget::button::standard(format!("Hesap: {email}"))
            .on_press(Message::ToggleContextPage(ContextPage::StoreAccount))
            .into()
    } else {
        widget::button::suggested("Giriş Yap")
            .on_press(Message::ToggleContextPage(ContextPage::StoreAccount))
            .into()
    };

    let mut row = widget::row::with_capacity(8)
        .push(widget::text::title3("Mağaza"))
        .push(
            widget::search_input(
                "Oyun veya uygulama ara (Play Store + F-Droid)...",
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
        .spacing(sp.space_xs)
        .align_y(Alignment::Center);

    if state.store_live_results.is_some() {
        row = row.push(widget::button::standard("Temizle").on_press(Message::ClearStoreSearch));
    }

    row = row
        .push(tab_button(
            "Keşfet",
            state.store_tab == StoreTab::Discover,
            Message::SetStoreTab(StoreTab::Discover),
        ))
        .push(tab_button(
            installed_label,
            state.store_tab == StoreTab::Installed,
            Message::SetStoreTab(StoreTab::Installed),
        ))
        .push(account_btn);

    cosmic_card(row)
}

fn hero_banner_card<'a>(state: &'a UiState, app: &'a StoreAppDetails) -> Element<'a, Message> {
    let sp = cosmic::theme::spacing();
    let is_installed = state.is_guest_app_installed(&app.package_name);
    let is_installing = state.store_installing_pkg.as_deref() == Some(app.package_name.as_str());
    let category = StoreCategory::classify(app).label();
    let source_tag = source_badge_label(app.source);
    let rating_text = app
        .rating
        .map_or_else(|| "Yeni".to_string(), |r| format!("{r:.1} ★"));
    let desc = if app.description.is_empty() {
        &app.summary
    } else {
        &app.description
    };

    let primary_btn = build_primary_app_button(app, is_installed, is_installing);

    let mut actions = widget::row::with_capacity(4)
        .push(primary_btn)
        .push(
            widget::button::standard("Detaylar").on_press(Message::OpenAppDetails {
                package_name: app.package_name.clone(),
                source: app.source.as_code().to_string(),
            }),
        )
        .spacing(sp.space_xs)
        .align_y(Alignment::Center);

    if app.source == StoreSource::GooglePlay && !state.play_auth.authenticated {
        actions = actions.push(
            widget::button::standard("Play Hesabı Bağla")
                .on_press(Message::ToggleContextPage(ContextPage::StoreAccount)),
        );
    }

    let info_col = widget::column::with_capacity(5)
        .push(widget::text::caption(format!(
            "ÖNE ÇIKAN • {category} • {source_tag} • {rating_text} • {}",
            compat_badge_label(app.compatibility)
        )))
        .push(widget::text::title2(&app.title))
        .push(widget::text::caption(format!(
            "{} • {}",
            app.developer, app.package_name
        )))
        .push(widget::text::body(desc))
        .push(actions)
        .spacing(sp.space_xs);

    let hero_row = widget::row::with_capacity(2)
        .push(app_icon_tile(state, app, 76.0))
        .push(info_col)
        .spacing(sp.space_l)
        .align_y(Alignment::Center);

    cosmic_card(hero_row)
}

fn category_and_filter_bar(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();

    let mut cat_row = widget::row::with_capacity(StoreCategory::all().len() + 1)
        .push(widget::text::caption("Kategori:"))
        .spacing(sp.space_xxs)
        .align_y(Alignment::Center);

    for &cat in StoreCategory::all() {
        cat_row = cat_row.push(tab_button(
            cat.label(),
            state.store_category == cat,
            Message::SetStoreCategory(cat),
        ));
    }

    let source_row = widget::row::with_capacity(7)
        .push(tab_button(
            "Tüm Kaynaklar",
            state.store_source_filter == StoreSourceFilter::All,
            Message::SetSourceFilter(StoreSourceFilter::All),
        ))
        .push(tab_button(
            "F-Droid (Hesapsız)",
            state.store_source_filter == StoreSourceFilter::FDroid,
            Message::SetSourceFilter(StoreSourceFilter::FDroid),
        ))
        .push(tab_button(
            "Google Play",
            state.store_source_filter == StoreSourceFilter::GooglePlay,
            Message::SetSourceFilter(StoreSourceFilter::GooglePlay),
        ))
        .push(tab_button(
            "Sadece Oynanabilir",
            state.store_compat_filter == CompatFilter::PlayableOnly,
            Message::SetCompatFilter(if state.store_compat_filter == CompatFilter::PlayableOnly {
                CompatFilter::All
            } else {
                CompatFilter::PlayableOnly
            }),
        ))
        .push(h_spacer())
        .push(
            widget::button::standard(if state.checking_updates {
                "Denetleniyor..."
            } else {
                "Güncellemeleri Denetle"
            })
            .on_press(Message::CheckUpdates),
        )
        .spacing(sp.space_xs)
        .align_y(Alignment::Center);

    widget::column::with_capacity(2)
        .push(widget::scrollable(cat_row).direction(
            cosmic::iced::widget::scrollable::Direction::Horizontal(
                cosmic::iced::widget::scrollable::Scrollbar::hidden(),
            ),
        ))
        .push(source_row)
        .spacing(sp.space_xs)
        .into()
}

fn store_grid_section(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let apps = state.filtered_store_apps();

    let heading_text = if state.store_live_results.is_some() {
        format!("Canlı Arama Sonuçları ({})", apps.len())
    } else if state.store_category == StoreCategory::All {
        format!("Keşfet & Öne Çıkan Oyunlar ({})", apps.len())
    } else {
        format!("{} ({})", state.store_category.label(), apps.len())
    };

    let mut section = widget::column::with_capacity((apps.len() / 3) + 2)
        .push(widget::text::title4(heading_text))
        .spacing(sp.space_s);

    if apps.is_empty() {
        return section
            .push(cosmic_card(widget::text::body(
                "Bu arama veya kategori filtresiyle eşleşen uygulama bulunamadı.",
            )))
            .into();
    }

    for chunk in apps.chunks(3) {
        let mut grid_row = widget::row::with_capacity(3).spacing(sp.space_s);
        for app in chunk {
            grid_row = grid_row
                .push(widget::container(store_grid_card(state, app)).width(Length::FillPortion(1)));
        }
        // Keep trailing row aligned to 3 equal columns
        for _ in chunk.len()..3 {
            grid_row = grid_row.push(widget::Space::new().width(Length::FillPortion(1)));
        }
        section = section.push(grid_row);
    }

    section.into()
}

fn store_grid_card<'a>(state: &'a UiState, app: &'a StoreAppDetails) -> Element<'a, Message> {
    let sp = cosmic::theme::spacing();
    let is_installed = state.is_guest_app_installed(&app.package_name);
    let is_installing = state.store_installing_pkg.as_deref() == Some(app.package_name.as_str());
    let rating = app
        .rating
        .map_or_else(|| "-".to_string(), |r| format!("{r:.1} ★"));
    let summary_short: String = if app.summary.is_empty() {
        app.package_name.clone()
    } else {
        truncate_chars(&app.summary, 68)
    };

    let header = widget::row::with_capacity(2)
        .push(app_icon_tile(state, app, 48.0))
        .push(
            widget::column::with_capacity(2)
                .push(widget::text::title4(&app.title))
                .push(widget::text::caption(format!(
                    "{} • {rating} • {}",
                    source_short_label(app.source),
                    StoreCategory::classify(app).label()
                )))
                .spacing(2),
        )
        .spacing(sp.space_s)
        .align_y(Alignment::Center);

    let buttons = widget::row::with_capacity(3)
        .push(
            widget::button::text("Önizle")
                .on_press(Message::SelectHeroApp(app.package_name.clone())),
        )
        .push(
            widget::button::text("Detay").on_press(Message::OpenAppDetails {
                package_name: app.package_name.clone(),
                source: app.source.as_code().to_string(),
            }),
        )
        .push(h_spacer())
        .push(build_compact_app_button(app, is_installed, is_installing))
        .spacing(sp.space_xxs)
        .align_y(Alignment::Center);

    cosmic_card(
        widget::column::with_capacity(3)
            .push(header)
            .push(widget::text::caption(summary_short))
            .push(buttons)
            .spacing(sp.space_xs),
    )
}

fn installed_apps_section(state: &UiState) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let active_name = state
        .viewport
        .active_instance_id
        .and_then(|id| state.instances.iter().find(|i| i.id == id))
        .map_or("Seçili örnek yok", |i| i.name.as_str());

    let top = widget::row::with_capacity(4)
        .push(widget::text::title4(format!(
            "Yüklü Android Uygulamaları — {active_name}"
        )))
        .push(h_spacer())
        .push(
            widget::button::suggested(if state.loading_guest_apps {
                "Yükleniyor..."
            } else {
                "Listeyi Yenile"
            })
            .on_press(Message::RefreshGuestApps),
        )
        .align_y(Alignment::Center);

    let mut col = widget::column::with_capacity(state.installed_guest_apps.len() + 3)
        .push(top)
        .spacing(sp.space_s);

    if state.installed_guest_apps.is_empty() {
        col = col.push(cosmic_card(
            widget::column::with_capacity(3)
                .push(widget::text::body(
                    "Çalışan Android örneğinde kullanıcı uygulaması bulunamadı veya örnek henüz başlatılmadı.",
                ))
                .push(widget::text::caption(
                    "Örneği başlatıp Android açıldıktan sonra 'Listeyi Yenile'ye basın veya Keşfet sekmesinden tek tıkla uygulama kurun.",
                ))
                .push(
                    widget::row::with_capacity(2)
                        .push(
                            widget::button::suggested("Keşfet'e Dön")
                                .on_press(Message::SetStoreTab(StoreTab::Discover)),
                        )
                        .push(
                            widget::button::standard("Listeyi Yenile")
                                .on_press(Message::RefreshGuestApps),
                        )
                        .spacing(sp.space_xs),
                )
                .spacing(sp.space_xs),
        ));
        return col.into();
    }

    for app in &state.installed_guest_apps {
        col = col.push(installed_app_row(state, app));
    }
    col.into()
}

fn installed_app_row<'a>(state: &'a UiState, app: &'a InstalledAppInfo) -> Element<'a, Message> {
    let sp = cosmic::theme::spacing();
    let icon_el: Element<'a, Message> =
        if let Some(path) = state.store_icon_paths.get(&app.package_name) {
            widget::image(widget::image::Handle::from_path(path))
                .width(Length::Fixed(40.0))
                .height(Length::Fixed(40.0))
                .into()
        } else {
            monogram_tile(&app.label, &app.package_name, 40.0)
        };

    cosmic_card(
        widget::row::with_capacity(5)
            .push(icon_el)
            .push(
                widget::column::with_capacity(2)
                    .push(widget::text::title4(&app.label))
                    .push(widget::text::caption(&app.package_name))
                    .spacing(2),
            )
            .push(h_spacer())
            .push(
                widget::button::suggested("Aç")
                    .on_press(Message::LaunchGuestApp(app.package_name.clone())),
            )
            .push(
                widget::button::destructive("Kaldır")
                    .on_press(Message::RequestUninstallApp(app.package_name.clone())),
            )
            .spacing(sp.space_s)
            .align_y(Alignment::Center),
    )
}

fn build_primary_app_button(
    app: &StoreAppDetails,
    is_installed: bool,
    is_installing: bool,
) -> Element<'_, Message> {
    if is_installing {
        widget::button::standard("Kuruluyor...").into()
    } else if is_installed {
        widget::button::suggested("Uygulamayı Aç")
            .on_press(Message::LaunchGuestApp(app.package_name.clone()))
            .into()
    } else {
        widget::button::suggested("Tek Tıkla Kur")
            .on_press(Message::RequestInstallApp {
                package_name: app.package_name.clone(),
                source: app.source.as_code().to_string(),
            })
            .into()
    }
}

fn build_compact_app_button(
    app: &StoreAppDetails,
    is_installed: bool,
    is_installing: bool,
) -> Element<'_, Message> {
    if is_installing {
        widget::button::standard("...").into()
    } else if is_installed {
        widget::button::suggested("Aç")
            .on_press(Message::LaunchGuestApp(app.package_name.clone()))
            .into()
    } else {
        widget::button::suggested("Kur")
            .on_press(Message::RequestInstallApp {
                package_name: app.package_name.clone(),
                source: app.source.as_code().to_string(),
            })
            .into()
    }
}

fn app_icon_tile<'a>(
    state: &'a UiState,
    app: &'a StoreAppDetails,
    size: f32,
) -> Element<'a, Message> {
    if let Some(icon_path) = state.store_icon_paths.get(&app.package_name)
        && icon_path.is_file()
    {
        return widget::image(widget::image::Handle::from_path(icon_path))
            .width(Length::Fixed(size))
            .height(Length::Fixed(size))
            .into();
    }
    monogram_tile(&app.title, &app.package_name, size)
}

fn monogram_tile<'a>(title: &str, pkg: &str, size: f32) -> Element<'a, Message> {
    let initials: String = title
        .split_whitespace()
        .filter_map(|w| w.chars().next())
        .take(2)
        .collect::<String>()
        .to_uppercase();
    let label = if initials.is_empty() {
        "AP".to_string()
    } else {
        initials
    };
    let bg = accent_color_for_package(pkg);

    widget::container(widget::text::title4(label))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center)
        .style(move |_theme| cosmic::iced::widget::container::Style {
            background: Some(Background::Color(bg)),
            text_color: Some(Color::WHITE),
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.18),
                width: 1.0,
                radius: 12.0.into(),
            },
            ..Default::default()
        })
        .into()
}

fn accent_color_for_package(pkg: &str) -> Color {
    const PALETTE: [Color; 8] = [
        Color::from_rgb(0.18, 0.52, 0.86),
        Color::from_rgb(0.82, 0.34, 0.24),
        Color::from_rgb(0.22, 0.62, 0.44),
        Color::from_rgb(0.56, 0.34, 0.80),
        Color::from_rgb(0.84, 0.54, 0.16),
        Color::from_rgb(0.16, 0.60, 0.68),
        Color::from_rgb(0.76, 0.28, 0.52),
        Color::from_rgb(0.32, 0.48, 0.78),
    ];
    let hash = pkg.bytes().fold(0usize, |acc, b| {
        acc.wrapping_mul(31).wrapping_add(usize::from(b))
    });
    PALETTE[hash % PALETTE.len()]
}

fn tab_button<'a>(
    label: impl Into<std::borrow::Cow<'a, str>>,
    active: bool,
    msg: Message,
) -> Element<'a, Message> {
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

const fn source_badge_label(source: StoreSource) -> &'static str {
    match source {
        StoreSource::GooglePlay => "Google Play",
        StoreSource::FDroid => "F-Droid (Hesapsız Tek Tık)",
        StoreSource::LocalPackage => "Yerel APK",
    }
}

const fn source_short_label(source: StoreSource) -> &'static str {
    match source {
        StoreSource::GooglePlay => "Play",
        StoreSource::FDroid => "F-Droid",
        StoreSource::LocalPackage => "APK",
    }
}

const fn compat_badge_label(badge: CompatibilityBadge) -> &'static str {
    match badge {
        CompatibilityBadge::Verified => "Doğrulandı",
        CompatibilityBadge::Playable => "Oynanabilir",
        CompatibilityBadge::RequiresArmTranslator => "ARM Çevirici",
        CompatibilityBadge::BlockedByAntiCheat => "Anti-Cheat Engelli",
        CompatibilityBadge::Unknown => "Bilinmiyor",
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut out: String = text.chars().take(max_chars).collect();
    if text.chars().count() > max_chars {
        out.push('…');
    }
    out
}
