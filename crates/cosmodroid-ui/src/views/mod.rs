//! Modular `libcosmic` page views using native COSMIC spacing, typography, and card styling.

pub mod instances;
pub mod keymapper;
pub mod library;
pub mod multi_instance;
pub mod onboarding;
pub mod settings;
pub mod store;

use cosmic::Element;
use cosmic::iced::Length;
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
