//! COSMIC-native desktop application built with `libcosmic` 1.0 and QEMU `D-Bus`/`DMA-BUF`
//! viewport bridging.

pub mod app;
pub mod display_bridge;
mod keymapper_tasks;
mod multi_instance_tasks;
mod release_tasks;
mod stage3_tasks;
pub mod state;
mod store_tasks;
mod viewport_tasks;
pub mod viewport_widget;
pub mod views;
pub mod vnc_client;

pub use app::CosmoDroidApp;
pub use state::AppSection;
