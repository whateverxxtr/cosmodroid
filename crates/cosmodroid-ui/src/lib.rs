//! COSMIC-native desktop application built with `libcosmic` 1.0 and QEMU `D-Bus`/`DMA-BUF`
//! viewport bridging.

pub mod app;
pub mod display_bridge;
pub mod state;
mod store_tasks;
pub mod views;

pub use app::CosmoDroidApp;
pub use state::AppSection;
