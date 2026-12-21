//! COSMIC native desktop application UI scaffold (`libcosmic` integration starts in Phase 2).
//!
//! This crate defines the top-level navigation model and COSMIC desktop theme configuration
//! discovery so Phase 2 can attach `libcosmic::Application` directly onto the verified core.

use serde::{Deserialize, Serialize};

/// Primary navigation sections displayed in the `libcosmic` `NavBar`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppSection {
    /// Installed Android apps across instances with one-click launch.
    Library,
    /// Native Play Store / F-Droid discovery & one-click installer.
    Store,
    /// Multi-Instance VM manager and active viewport tabs.
    Instances,
    /// Hardware diagnostics, GPU backend, overlays, and COSMIC integration settings.
    Settings,
}

impl AppSection {
    /// Returns all top-level sections in sidebar display order.
    pub const fn all() -> &'static [Self] {
        &[Self::Library, Self::Store, Self::Instances, Self::Settings]
    }
}
