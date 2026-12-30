//! Modular `libcosmic` page views using native COSMIC spacing, typography, and card styling.

pub mod app_tabs;
pub mod instances;
pub mod keymapper;
pub mod library;
pub mod multi_instance;
pub mod onboarding;
pub mod settings;
pub mod store;

use std::path::Path;

use cosmic::Element;
use cosmic::iced::alignment::{Horizontal, Vertical};
use cosmic::iced::{Background, Border, Color, Length};
use cosmic::widget;

/// Wraps any child element inside a native COSMIC-themed card container that automatically
/// follows dark/light mode, accent borders, corner radii, and frosted glass surfaces.
pub fn cosmic_card<'a, M: 'static>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    let spacing = cosmic::theme::spacing();
    widget::container(content)
        .padding(spacing.space_m)
        .width(Length::Fill)
        .class(cosmic::style::Container::Card)
        .into()
}

/// Flexible horizontal spacer filling remaining row width.
pub fn h_spacer() -> widget::Space {
    widget::space().width(Length::Fill)
}

/// Flexible vertical spacer filling remaining column height.
pub fn v_spacer() -> widget::Space {
    widget::space().height(Length::Fill)
}

/// Renders an Android application icon from extracted PNG bytes, a cached icon file path,
/// or a vibrant deterministic rounded monogram tile when no bitmap icon is available yet.
pub fn app_icon_widget<'a, M: 'static>(
    title: &str,
    package_name: &str,
    icon_png: Option<&[u8]>,
    cached_path: Option<&Path>,
    size: f32,
) -> Element<'a, M> {
    if let Some(bytes) = icon_png
        && !bytes.is_empty()
    {
        return widget::image(widget::image::Handle::from_bytes(bytes.to_vec()))
            .width(Length::Fixed(size))
            .height(Length::Fixed(size))
            .into();
    }
    if let Some(path) = cached_path
        && path.is_file()
    {
        return widget::image(widget::image::Handle::from_path(path))
            .width(Length::Fixed(size))
            .height(Length::Fixed(size))
            .into();
    }
    monogram_badge(title, package_name, size)
}

/// Renders a rounded colorful two-letter monogram icon badge keyed deterministically by package name.
pub fn monogram_badge<'a, M: 'static>(
    title: &str,
    package_name: &str,
    size: f32,
) -> Element<'a, M> {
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
    let bg = accent_color_for_package(package_name);
    let radius = (size * 0.24).clamp(8.0, 18.0);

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
                radius: radius.into(),
            },
            ..Default::default()
        })
        .into()
}

/// Formats accumulated playtime in seconds as a compact Turkish badge label.
#[must_use]
pub fn format_playtime(secs: u64) -> String {
    if secs == 0 {
        "Yeni".into()
    } else if secs < 60 {
        "<1 dk".into()
    } else if secs < 3600 {
        format!("{} dk", secs / 60)
    } else {
        let tenths = secs.saturating_mul(10) / 3600;
        format!("{}.{} sa", tenths / 10, tenths % 10)
    }
}

fn accent_color_for_package(pkg: &str) -> Color {
    const PALETTE: [Color; 8] = [
        Color::from_rgb(0.18, 0.52, 0.86),
        Color::from_rgb(0.82, 0.34, 0.24),
        Color::from_rgb(0.17, 0.64, 0.45),
        Color::from_rgb(0.55, 0.32, 0.82),
        Color::from_rgb(0.84, 0.54, 0.14),
        Color::from_rgb(0.16, 0.62, 0.72),
        Color::from_rgb(0.76, 0.26, 0.52),
        Color::from_rgb(0.32, 0.44, 0.78),
    ];
    let hash = pkg.bytes().fold(0usize, |acc, b| {
        acc.wrapping_mul(31).wrapping_add(b as usize)
    });
    PALETTE[hash % PALETTE.len()]
}
