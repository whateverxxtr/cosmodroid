//! BlueStacks-style top application tab strip and host drag-and-drop overlay banner.

use cosmic::Element;
use cosmic::iced::alignment::{Horizontal, Vertical};
use cosmic::iced::{Alignment, Background, Border, Color, Length};
use cosmic::widget;

use crate::app::Message;
use crate::state::{AppSection, UiState};
use crate::views::{app_icon_widget, h_spacer};

/// Renders the compact BlueStacks-style tab bar (`Uygulamalarım`, `Mağaza`, plus live app tabs)
/// and an accented drop-zone banner whenever the user drags a file over the `CosmoDroid` window.
pub fn view(state: &UiState, active_section: AppSection) -> Element<'_, Message> {
    let sp = cosmic::theme::spacing();
    let mut strip = widget::row::with_capacity(state.open_app_tabs.len() + 6)
        .spacing(sp.space_xxs)
        .align_y(Alignment::Center);

    let library_btn = if active_section == AppSection::Library {
        widget::button::suggested("Uygulamalarım")
    } else {
        widget::button::standard("Uygulamalarım")
    }
    .on_press(Message::JumpToLibrary);

    let store_btn = if active_section == AppSection::Store {
        widget::button::suggested("Mağaza")
    } else {
        widget::button::standard("Mağaza")
    }
    .on_press(Message::JumpToStore);

    strip = strip.push(library_btn).push(store_btn);

    if !state.open_app_tabs.is_empty()
        || (active_section == AppSection::Instances
            && state.viewport.reveal_raw_viewport
            && state.viewport.active_app_package.is_none())
    {
        strip = strip.push(widget::text::caption("│"));
    }

    for tab in &state.open_app_tabs {
        let is_active = active_section == AppSection::Instances
            && state.viewport.active_app_package.as_deref() == Some(tab.package_name.as_str());
        strip = strip.push(build_app_tab_pill(
            state,
            &tab.package_name,
            &tab.label,
            is_active,
        ));
    }

    if active_section == AppSection::Instances
        && state.viewport.reveal_raw_viewport
        && state.viewport.active_app_package.is_none()
    {
        strip = strip.push(
            widget::button::suggested("Android Masaüstü").on_press(Message::OpenRawAndroidDesktop),
        );
    }

    strip = strip.push(h_spacer());

    if active_section == AppSection::Instances
        && state.viewport.show_fps_hud
        && let Some((w, h)) = state.viewport.vnc_resolution
    {
        strip = strip.push(widget::text::caption(format!(
            "{w}×{h} • {:.0} FPS",
            state.viewport.fps
        )));
    }

    let bar_card = widget::container(strip)
        .padding([sp.space_xxs, sp.space_s])
        .width(Length::Fill)
        .class(cosmic::style::Container::Card);

    if state.dragging_file_over {
        let drop_banner = widget::container(
            widget::text::body(
                "Dosyayı buraya bırakın: .apk / .xapk / .apkm otomatik kurulur — medya ve belgeler Android İndirilenler'e aktarılır.",
            ),
        )
        .width(Length::Fill)
        .padding([sp.space_xs, sp.space_m])
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center)
        .style(|_theme| cosmic::iced::widget::container::Style {
            background: Some(Background::Color(Color::from_rgba(0.16, 0.52, 0.86, 0.25))),
            border: Border {
                color: Color::from_rgb(0.28, 0.68, 0.98),
                width: 1.5,
                radius: 8.0.into(),
            },
            ..Default::default()
        });

        widget::column::with_capacity(2)
            .push(bar_card)
            .push(drop_banner)
            .spacing(sp.space_xxs)
            .width(Length::Fill)
            .into()
    } else {
        bar_card.into()
    }
}

fn build_app_tab_pill<'a>(
    state: &'a UiState,
    package_name: &'a str,
    label: &'a str,
    is_active: bool,
) -> Element<'a, Message> {
    let sp = cosmic::theme::spacing();
    let cached_path = state.store_icon_paths.get(package_name).map(AsRef::as_ref);
    let mini_icon = app_icon_widget(
        label,
        package_name,
        state.app_icon_png_for(package_name),
        cached_path,
        18.0,
    );

    let short_label = truncate_tab_label(label, 20);
    let focus_btn = if is_active {
        widget::button::suggested(short_label)
    } else {
        widget::button::standard(short_label)
    }
    .on_press(Message::SwitchToAppTab(package_name.to_string()));

    let close_btn =
        widget::button::text("×").on_press(Message::CloseAppTab(package_name.to_string()));

    widget::row::with_capacity(3)
        .push(mini_icon)
        .push(focus_btn)
        .push(close_btn)
        .spacing(sp.space_xxxs)
        .align_y(Alignment::Center)
        .into()
}

fn truncate_tab_label(label: &str, max_chars: usize) -> String {
    let mut chars = label.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}
