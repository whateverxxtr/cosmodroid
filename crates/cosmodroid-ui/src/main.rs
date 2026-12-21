//! `cosmodroid-ui` — Native COSMIC desktop application entrypoint for `CosmoDroid`.

use cosmodroid_ui::CosmoDroidApp;
use tracing_subscriber::EnvFilter;

fn main() -> cosmic::iced::Result {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")),
        )
        .init();

    let settings = cosmic::app::Settings::default()
        .size_limits(
            cosmic::iced::Limits::NONE
                .min_width(760.0)
                .min_height(520.0),
        )
        .size(cosmic::iced::Size::new(1280.0, 800.0));

    cosmic::app::run::<CosmoDroidApp>(settings, ())
}
