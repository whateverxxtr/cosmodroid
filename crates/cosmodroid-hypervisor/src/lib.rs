//! Hypervisor backend abstraction (`QEMU/KVM` + `QMP` and `crosvm`), `CoW` `qcow2` disk
//! management, and runtime GPU backend resolution.

pub mod disk;
pub mod gpu;
pub mod qemu;
pub mod qmp;

use std::path::PathBuf;

use async_trait::async_trait;
use cosmodroid_core::{GpuBackend, HypervisorKind, InstanceConfig, InstanceState};
use thiserror::Error;
use uuid::Uuid;

pub use disk::{Qcow2DiskInfo, clone_userdata_cow, ensure_userdata_disk, inspect_disk};
pub use gpu::{fallback_chain_for, resolve_gpu_backend};
pub use qemu::{QemuBackend, build_qemu_args};
pub use qmp::{QmpClient, QmpError, QmpStatus};

/// Errors returned by hypervisor backends and disk managers.
#[derive(Debug, Error)]
pub enum HypervisorError {
    #[error("invalid VM configuration: {0}")]
    InvalidConfig(String),

    #[error("required hypervisor binary '{binary}' was not found on PATH")]
    BinaryNotFound { binary: String },

    #[error("missing required boot artifact ({role}) at {path}")]
    MissingArtifact { role: String, path: PathBuf },

    #[error("VM instance {0} is already running")]
    AlreadyRunning(Uuid),

    #[error("VM instance {0} is not currently running")]
    NotRunning(Uuid),

    #[error("hypervisor exited prematurely ({status}); inspect log at {log_path}")]
    ExitedEarly { status: String, log_path: PathBuf },

    #[error("timed out waiting for hypervisor QMP control socket; inspect log at {log_path}")]
    StartupTimeout { log_path: PathBuf },

    #[error("QMP error: {0}")]
    Qmp(#[from] QmpError),

    #[error("disk operation failed: {0}")]
    DiskOperation(String),

    #[error("hypervisor backend '{0:?}' is not yet implemented in this phase")]
    NotImplemented(HypervisorKind),

    #[error("I/O error communicating with hypervisor: {0}")]
    Io(#[from] std::io::Error),
}

/// Single read-only modular `EROFS` overlay image mounted into the Android VM (`/dev/block/vd*`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayMount {
    pub id: String,
    pub path: PathBuf,
}

/// Resolved host-side disk and socket paths required to boot an Android VM instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchArtifacts {
    pub kernel_path: PathBuf,
    pub initrd_path: PathBuf,
    pub system_erofs_path: PathBuf,
    pub vendor_erofs_path: PathBuf,
    pub userdata_disk_path: PathBuf,
    /// Optional read-only `EROFS` overlay modules (`microG`, ARM translator, etc.).
    pub overlay_erofs_mounts: Vec<OverlayMount>,
    pub qmp_socket_path: PathBuf,
    pub display_dbus_addr: Option<String>,
    pub virtiofs_socket_path: Option<PathBuf>,
    pub passt_socket_path: Option<PathBuf>,
    pub resolved_gpu: GpuBackend,
}

/// Uniform async lifecycle contract implemented by both [`QemuBackend`] (Phase 1)
/// and `CrosvmBackend` (Phase 7).
#[async_trait]
pub trait HypervisorBackend: Send + Sync {
    /// Returns which hypervisor engine backs this implementation.
    fn kind(&self) -> HypervisorKind;

    /// Launches the Android VM instance.
    async fn start(
        &self,
        config: &InstanceConfig,
        artifacts: &LaunchArtifacts,
    ) -> Result<(), HypervisorError>;

    /// Gracefully stops a running VM instance (falling back to force power-off on timeout).
    async fn stop(&self, instance_id: Uuid) -> Result<(), HypervisorError>;

    /// Pauses VM execution (used by Eco-Mode when unfocused).
    async fn pause(&self, instance_id: Uuid) -> Result<(), HypervisorError>;

    /// Resumes a paused VM instance.
    async fn resume(&self, instance_id: Uuid) -> Result<(), HypervisorError>;

    /// Queries the current lifecycle state of an instance.
    async fn state(&self, instance_id: Uuid) -> Result<InstanceState, HypervisorError>;
}
