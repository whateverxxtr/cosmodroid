//! Common error types for `cosmodroid-core`.

use std::path::PathBuf;
use thiserror::Error;

/// Convenience result alias for `cosmodroid-core`.
pub type Result<T> = std::result::Result<T, CoreError>;

/// Errors produced by core configuration, validation, or path resolution.
#[derive(Debug, Error)]
pub enum CoreError {
    /// Failed to resolve standard Linux XDG directories.
    #[error("could not resolve XDG base directories for CosmoDroid")]
    XdgResolutionFailed,

    /// Filesystem I/O failure tied to a specific path.
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// Invalid instance or resource configuration.
    #[error("invalid configuration: {0}")]
    InvalidConfig(String),

    /// Requested instance or config resource was not found.
    #[error("not found: {0}")]
    NotFound(String),

    /// Failed to parse a `.ron` configuration file.
    #[error("failed to parse RON file {path}: {source}")]
    RonParse {
        path: PathBuf,
        #[source]
        source: ron::error::SpannedError,
    },

    /// Failed to serialize a `.ron` configuration file.
    #[error("failed to serialize RON configuration: {0}")]
    RonSerialize(#[from] ron::Error),
}
